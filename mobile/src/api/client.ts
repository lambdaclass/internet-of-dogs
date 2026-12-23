/**
 * Fetch wrapper for the Internet of Dogs REST API.
 *
 * - Sends `Authorization: Bearer pts_...` whenever a session token is set.
 *   Bearer-authenticated requests skip the backend's browser `Origin` check.
 * - Sends `Content-Type: application/json` only with a body: the backend
 *   answers `415` to a JSON endpoint without it, and endpoints with an
 *   optional body (`POST .../lost`) accept an empty one with no type.
 * - Resolves `204 No Content` (and any empty 2xx body) to `undefined`.
 * - Rejects with `ApiError` for every failure: an HTTP error (the backend's
 *   `{"error": "..."}` message when there is one), a network failure, a
 *   timeout, a caller abort, or a 2xx body that is not JSON.
 * - Calls the `onUnauthorized` handlers on a `401` to a request that carried
 *   the current session token, so the app can drop the session and return to
 *   sign-in (M1). A `401` to a request sent with a token that has since been
 *   replaced or cleared does not fire them.
 * - Calls the `onNetworkFailure` handlers when no response arrived, so the
 *   app can check whether it is offline (`./connectivity.ts`).
 */

import { config } from '../config';

export type HttpMethod = 'GET' | 'POST' | 'PATCH' | 'DELETE';

/**
 * Why a request failed: `http` (the server answered with an error status),
 * `network` (no response: offline, DNS, TLS, refused), `timeout`, `aborted`
 * (the caller's `signal`), or `invalid_response` (a 2xx body that is not JSON).
 */
export type ApiErrorKind =
  | 'http'
  | 'network'
  | 'timeout'
  | 'aborted'
  | 'invalid_response';

export interface ApiErrorInit {
  kind: ApiErrorKind;
  status: number;
  method: HttpMethod;
  path: string;
  message: string;
  body?: unknown;
  retryAfterSeconds?: number | null;
  cause?: unknown;
}

export class ApiError extends Error {
  readonly kind: ApiErrorKind;
  /** The HTTP status, or `0` when no response arrived. */
  readonly status: number;
  readonly method: HttpMethod;
  /** The request path, without base URL or query. */
  readonly path: string;
  /** The parsed JSON body of the response, or `null`. */
  readonly body: unknown;
  /** Whole seconds to wait before trying again (`Retry-After`), or `null`. */
  readonly retryAfterSeconds: number | null;

  constructor(init: ApiErrorInit) {
    super(init.message);
    // Keep `instanceof` working when Babel compiles the class to ES5.
    Object.setPrototypeOf(this, ApiError.prototype);
    this.name = 'ApiError';
    this.kind = init.kind;
    this.status = init.status;
    this.method = init.method;
    this.path = init.path;
    this.body = init.body ?? null;
    this.retryAfterSeconds = init.retryAfterSeconds ?? null;
    if (init.cause !== undefined) {
      this.cause = init.cause;
    }
  }

  get isUnauthorized(): boolean {
    return this.status === 401;
  }

  get isNotFound(): boolean {
    return this.status === 404;
  }

  /** No response arrived (network failure or timeout), so a retry may help. */
  get isConnectivity(): boolean {
    return this.kind === 'network' || this.kind === 'timeout';
  }
}

/** What to tell the person about a failed request (or any other error). */
export function describeError(
  error: unknown,
  fallback = 'Something went wrong. Please try again.',
): string {
  if (error instanceof ApiError) {
    if (error.isConnectivity) {
      return 'Could not reach the server. Check your connection and try again.';
    }
    return error.message;
  }
  return error instanceof Error ? error.message : fallback;
}

export interface UnauthorizedEvent {
  method: HttpMethod;
  path: string;
  error: ApiError;
}

export type UnauthorizedHandler = (event: UnauthorizedEvent) => void;

export type QueryValue = string | number | boolean | null | undefined;
export type Query = Readonly<Record<string, QueryValue>>;

export interface RequestOptions {
  /** Query parameters; `undefined` and `null` values are left out. */
  query?: Query;
  /**
   * Non-2xx statuses whose JSON body is returned instead of rejecting, e.g.
   * `503` from `/health`, whose body says what is degraded.
   */
  acceptStatus?: readonly number[];
  /** Aborts the request (rejects with kind `aborted`). */
  signal?: AbortSignal;
  /** Overrides the client's timeout for this request. */
  timeoutMs?: number;
}

/** The subset of `fetch` the client uses, so tests can fake it without a DOM. */
export interface FetchInit {
  method: HttpMethod;
  headers: Record<string, string>;
  body?: string;
  signal: AbortSignal;
}

export interface FetchResponse {
  status: number;
  headers: { get(name: string): string | null };
  text(): Promise<string>;
}

export type FetchLike = (
  url: string,
  init: FetchInit,
) => Promise<FetchResponse>;

export interface ApiClientOptions {
  /** Origin (optionally with a path prefix) without a trailing slash. */
  baseUrl: string;
  /** Defaults to the global `fetch`, looked up on each call. */
  fetchImpl?: FetchLike;
  /** Per-request timeout; defaults to `DEFAULT_TIMEOUT_MS`. */
  timeoutMs?: number;
}

export interface ApiClient {
  readonly baseUrl: string;
  /** Set the `pts_...` session token sent as `Authorization: Bearer`, or `null` to stop. */
  setAuthToken(token: string | null): void;
  getAuthToken(): string | null;
  /** Register a `401` handler; returns a function that unregisters it. */
  onUnauthorized(handler: UnauthorizedHandler): () => void;
  /** Register a handler for requests without a response (network failure or timeout). */
  onNetworkFailure(handler: () => void): () => void;
  /**
   * Send a request to `path` (which must start with `/`) and resolve with the
   * parsed JSON body, or `undefined` for an empty body (`204`).
   */
  request<T>(
    method: HttpMethod,
    path: string,
    body?: unknown,
    options?: RequestOptions,
  ): Promise<T>;
}

export const DEFAULT_TIMEOUT_MS = 15_000;

/** `?a=1&b=x%20y` from `query` (empty when nothing is set). */
export function buildQuery(query: Query | undefined): string {
  if (query === undefined) {
    return '';
  }
  const pairs: string[] = [];
  for (const [key, value] of Object.entries(query)) {
    if (value === undefined || value === null) {
      continue;
    }
    pairs.push(
      `${encodeURIComponent(key)}=${encodeURIComponent(String(value))}`,
    );
  }
  return pairs.length === 0 ? '' : `?${pairs.join('&')}`;
}

function parseJson(text: string): { ok: true; value: unknown } | { ok: false } {
  try {
    return { ok: true, value: JSON.parse(text) };
  } catch {
    return { ok: false };
  }
}

/** The backend's `{"error": "<message>"}`, if the body is one. */
function errorMessageOf(body: unknown): string | undefined {
  if (typeof body === 'object' && body !== null && 'error' in body) {
    const { error } = body as { error: unknown };
    if (typeof error === 'string' && error !== '') {
      return error;
    }
  }
  return undefined;
}

/** The delay of a `Retry-After: <seconds>` header (this API never sends dates). */
function retryAfterOf(response: FetchResponse): number | null {
  const value = response.headers.get('Retry-After')?.trim() ?? '';
  return /^\d+$/.test(value) ? Number(value) : null;
}

const defaultFetch: FetchLike = (url, init) => fetch(url, init);

export function createApiClient(options: ApiClientOptions): ApiClient {
  const baseUrl = options.baseUrl.replace(/\/+$/, '');
  const fetchImpl = options.fetchImpl ?? defaultFetch;
  const defaultTimeoutMs = options.timeoutMs ?? DEFAULT_TIMEOUT_MS;
  let authToken: string | null = null;
  const unauthorizedHandlers = new Set<UnauthorizedHandler>();
  const networkFailureHandlers = new Set<() => void>();

  function notifyUnauthorized(event: UnauthorizedEvent): void {
    for (const handler of [...unauthorizedHandlers]) {
      try {
        handler(event);
      } catch (error) {
        // A failing handler must neither replace the ApiError the caller
        // awaits nor crash a release build; LogBox still shows it in debug.
        console.error('onUnauthorized handler failed', error);
      }
    }
  }

  async function request<T>(
    method: HttpMethod,
    path: string,
    body?: unknown,
    requestOptions: RequestOptions = {},
  ): Promise<T> {
    if (!path.startsWith('/')) {
      throw new TypeError(`API path must start with "/": ${path}`);
    }
    const url = `${baseUrl}${path}${buildQuery(requestOptions.query)}`;
    const sentToken = authToken;

    const fail = (
      kind: ApiErrorKind,
      status: number,
      message: string,
      extra: Pick<ApiErrorInit, 'body' | 'retryAfterSeconds' | 'cause'> = {},
    ) => new ApiError({ kind, status, method, path, message, ...extra });

    const callerSignal = requestOptions.signal;
    if (callerSignal?.aborted) {
      throw fail('aborted', 0, `${method} ${path} was aborted`);
    }

    // One controller covers the timeout and the caller's signal for the whole
    // exchange, reading the body included.
    const controller = new AbortController();
    const headers: Record<string, string> = { Accept: 'application/json' };
    if (sentToken !== null) {
      headers.Authorization = `Bearer ${sentToken}`;
    }
    const init: FetchInit = { method, headers, signal: controller.signal };
    if (body !== undefined) {
      headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(body);
    }

    let timedOut = false;
    const timeoutMs = requestOptions.timeoutMs ?? defaultTimeoutMs;
    const timer = setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, timeoutMs);
    const onCallerAbort = () => controller.abort();
    callerSignal?.addEventListener('abort', onCallerAbort);

    let status: number;
    let retryAfterSeconds: number | null;
    let text: string;
    try {
      const response = await fetchImpl(url, init);
      status = response.status;
      retryAfterSeconds = retryAfterOf(response);
      text = await response.text();
    } catch (cause) {
      const what = `${method} ${path}`;
      if (timedOut) {
        const message = `${what} timed out after ${timeoutMs} ms`;
        networkFailureHandlers.forEach(handler => handler());
        throw fail('timeout', 0, message, { cause });
      }
      if (callerSignal?.aborted) {
        throw fail('aborted', 0, `${what} was aborted`, { cause });
      }
      const reason = cause instanceof Error ? cause.message : String(cause);
      const message = `Network request failed (${what}): ${reason}`;
      networkFailureHandlers.forEach(handler => handler());
      throw fail('network', 0, message, { cause });
    } finally {
      clearTimeout(timer);
      callerSignal?.removeEventListener('abort', onCallerAbort);
    }

    const accepted =
      (status >= 200 && status < 300) ||
      (requestOptions.acceptStatus?.includes(status) ?? false);

    if (accepted) {
      if (status === 204 || text.trim() === '') {
        return undefined as T;
      }
      const parsed = parseJson(text);
      if (!parsed.ok) {
        throw fail(
          'invalid_response',
          status,
          `${method} ${path} returned invalid JSON`,
        );
      }
      return parsed.value as T;
    }

    const parsed = parseJson(text);
    const errorBody = parsed.ok ? parsed.value : null;
    const message = errorMessageOf(errorBody) ?? `HTTP ${status}`;
    const error = fail('http', status, message, {
      body: errorBody,
      retryAfterSeconds,
    });
    if (status === 401 && sentToken !== null && sentToken === authToken) {
      notifyUnauthorized({ method, path, error });
    }
    throw error;
  }

  return {
    baseUrl,
    setAuthToken: token => {
      authToken = token;
    },
    getAuthToken: () => authToken,
    onUnauthorized: handler => {
      unauthorizedHandlers.add(handler);
      return () => {
        unauthorizedHandlers.delete(handler);
      };
    },
    onNetworkFailure: handler => {
      networkFailureHandlers.add(handler);
      return () => {
        networkFailureHandlers.delete(handler);
      };
    },
    request,
  };
}

/** The app-wide client, talking to `config.apiBaseUrl`. */
export const apiClient: ApiClient = createApiClient({
  baseUrl: config.apiBaseUrl,
});

export const setAuthToken = apiClient.setAuthToken;
export const getAuthToken = apiClient.getAuthToken;
export const onUnauthorized = apiClient.onUnauthorized;
export const request = apiClient.request;
