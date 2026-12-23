/**
 * A scripted stand-in for `fetch`: answers requests in order from a queue of
 * responses (or errors), and records what was sent.
 */

import type { FetchInit, FetchLike, FetchResponse } from '../src/api/client';

export interface SentRequest {
  url: string;
  method: string;
  headers: Record<string, string>;
  /** The raw body string, if any. */
  body: string | undefined;
  /** The body parsed as JSON, or `undefined` without a body. */
  json: unknown;
  signal: AbortSignal;
}

export type Reply =
  | FetchResponse
  | Error
  | ((url: string, init: FetchInit) => Promise<FetchResponse>);

/**
 * A response with a JSON body (`undefined` = empty body, a string = sent as
 * is). Header names are given in lowercase.
 */
export function reply(
  status: number,
  body?: unknown,
  headers: Record<string, string> = {},
): FetchResponse {
  const text =
    body === undefined
      ? ''
      : typeof body === 'string'
      ? body
      : JSON.stringify(body);
  return {
    status,
    headers: { get: name => headers[name.toLowerCase()] ?? null },
    text: () => Promise.resolve(text),
  };
}

/** Never answers; rejects like `fetch` once the request's signal aborts. */
export const hang: Reply = (_url, init) =>
  new Promise((_resolve, reject) => {
    init.signal.addEventListener('abort', () => {
      const error = new Error('Aborted');
      error.name = 'AbortError';
      reject(error);
    });
  });

export function scriptedFetch(...replies: Reply[]) {
  const queue = [...replies];
  const sent: SentRequest[] = [];

  const fetchImpl = jest.fn<Promise<FetchResponse>, [string, FetchInit]>(
    async (url, init) => {
      sent.push({
        url,
        method: init.method,
        headers: { ...init.headers },
        body: init.body,
        json: init.body === undefined ? undefined : JSON.parse(init.body),
        signal: init.signal,
      });
      const next = queue.shift() ?? reply(200, {});
      if (next instanceof Error) {
        throw next;
      }
      return typeof next === 'function' ? next(url, init) : next;
    },
  );

  return {
    fetchImpl: fetchImpl as FetchLike & typeof fetchImpl,
    sent,
    /** The most recent request (throws when nothing was sent). */
    last(): SentRequest {
      const request = sent[sent.length - 1];
      if (request === undefined) {
        throw new Error('No request was sent');
      }
      return request;
    },
  };
}

/**
 * A `fetch` that answers by `"METHOD /path"` (query string ignored), for
 * screens whose requests run concurrently. A route with a list answers its
 * entries in order and then repeats the last one; an unknown route is
 * `404 {"error": "Not found"}`. After `setOffline(true)` every request fails.
 */
export function routedFetch(routes: Record<string, Reply | Reply[]> = {}) {
  const table = new Map<string, Reply[]>(
    Object.entries(routes).map(([route, replies]) => [
      route,
      Array.isArray(replies) ? [...replies] : [replies],
    ]),
  );
  const sent: SentRequest[] = [];
  let offline = false;

  const fetchImpl = jest.fn<Promise<FetchResponse>, [string, FetchInit]>(
    async (url, init) => {
      sent.push({
        url,
        method: init.method,
        headers: { ...init.headers },
        body: init.body,
        json: init.body === undefined ? undefined : JSON.parse(init.body),
        signal: init.signal,
      });
      if (offline) {
        throw new TypeError('Network request failed');
      }
      const path = url.replace(/^[a-z]+:\/\/[^/]+/i, '').split('?')[0];
      const queue = table.get(`${init.method} ${path}`);
      const next =
        queue === undefined
          ? reply(404, { error: 'Not found' })
          : queue.length > 1
          ? queue.shift()
          : queue[0];
      if (next === undefined) {
        throw new Error(`No reply for ${init.method} ${path}`);
      }
      if (next instanceof Error) {
        throw next;
      }
      return typeof next === 'function' ? next(url, init) : next;
    },
  );

  return {
    fetchImpl: fetchImpl as FetchLike & typeof fetchImpl,
    sent,
    setOffline(value: boolean) {
      offline = value;
    },
    /** Replace (or add) the answers of a route. */
    route(route: string, replies: Reply | Reply[]) {
      table.set(route, Array.isArray(replies) ? [...replies] : [replies]);
    },
    /** The requests sent to `"METHOD /path"`. */
    requests(route: string): SentRequest[] {
      return sent.filter(
        request =>
          `${request.method} ${
            request.url.replace(/^[a-z]+:\/\/[^/]+/i, '').split('?')[0]
          }` === route,
      );
    },
  };
}
