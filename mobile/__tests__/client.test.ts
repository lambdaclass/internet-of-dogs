import {
  ApiError,
  buildQuery,
  createApiClient,
  type UnauthorizedEvent,
} from '../src/api/client';
import { hang, reply, scriptedFetch } from '../test-utils/fetch';

const BASE = 'https://api.example.test';

function setup(...replies: Parameters<typeof scriptedFetch>) {
  const fetch = scriptedFetch(...replies);
  const client = createApiClient({ baseUrl: BASE, fetchImpl: fetch.fetchImpl });
  return { client, ...fetch };
}

async function rejection(promise: Promise<unknown>): Promise<ApiError> {
  try {
    await promise;
  } catch (error) {
    expect(error).toBeInstanceOf(ApiError);
    return error as ApiError;
  }
  throw new Error('Expected the request to reject');
}

describe('request headers and body', () => {
  it('sends no Authorization header without a session token', async () => {
    const { client, last } = setup(reply(200, { ok: true }));

    await client.request('GET', '/api/v1/devices');

    expect(last().url).toBe(`${BASE}/api/v1/devices`);
    expect(last().method).toBe('GET');
    expect(last().headers).toEqual({ Accept: 'application/json' });
    expect(last().body).toBeUndefined();
  });

  it('injects the Bearer token once set, and stops after clearing it', async () => {
    const { client, sent } = setup();

    client.setAuthToken('pts_abc123');
    await client.request('GET', '/api/v1/auth/me');
    client.setAuthToken(null);
    await client.request('GET', '/api/v1/auth/me');

    expect(sent[0]?.headers.Authorization).toBe('Bearer pts_abc123');
    expect(sent[1]?.headers).not.toHaveProperty('Authorization');
    expect(client.getAuthToken()).toBeNull();
  });

  it('sends a JSON body with Content-Type only when there is a body', async () => {
    const { client, sent } = setup(reply(201, { id: 'z1' }), reply(200, {}));

    await client.request('POST', '/api/v1/devices', {
      name: 'Luna',
      hardware_id: 'HW-1',
    });
    await client.request('POST', '/api/v1/devices/d1/lost');

    expect(sent[0]?.headers['Content-Type']).toBe('application/json');
    expect(sent[0]?.body).toBe('{"name":"Luna","hardware_id":"HW-1"}');
    expect(sent[1]?.headers).not.toHaveProperty('Content-Type');
    expect(sent[1]?.body).toBeUndefined();
  });

  it('serializes falsy bodies such as null', async () => {
    const { client, last } = setup();

    await client.request('PATCH', '/x', null);

    expect(last().body).toBe('null');
    expect(last().headers['Content-Type']).toBe('application/json');
  });

  it('strips trailing slashes from the base URL', async () => {
    const fetch = scriptedFetch();
    const client = createApiClient({
      baseUrl: `${BASE}/prefix//`,
      fetchImpl: fetch.fetchImpl,
    });

    await client.request('GET', '/health');

    expect(client.baseUrl).toBe(`${BASE}/prefix`);
    expect(fetch.last().url).toBe(`${BASE}/prefix/health`);
  });

  it('rejects paths that do not start with a slash', async () => {
    const { client, fetchImpl } = setup();

    await expect(client.request('GET', 'health')).rejects.toThrow(TypeError);
    expect(fetchImpl).not.toHaveBeenCalled();
  });
});

describe('responses', () => {
  it('resolves 204 No Content to undefined', async () => {
    const { client } = setup(reply(204));

    await expect(
      client.request('DELETE', '/api/v1/devices/d1'),
    ).resolves.toBeUndefined();
  });

  it('resolves an empty 2xx body to undefined', async () => {
    const { client } = setup(reply(200, ''));

    await expect(client.request('POST', '/x')).resolves.toBeUndefined();
  });

  it('parses a JSON body', async () => {
    const { client } = setup(reply(200, { devices: [] }));

    await expect(client.request('GET', '/api/v1/devices')).resolves.toEqual({
      devices: [],
    });
  });

  it('rejects a 2xx body that is not JSON', async () => {
    const { client } = setup(reply(200, '<html>proxy</html>'));

    const error = await rejection(client.request('GET', '/health'));

    expect(error.kind).toBe('invalid_response');
    expect(error.status).toBe(200);
  });

  it('returns the body of an accepted non-2xx status', async () => {
    const { client } = setup(
      reply(503, { status: 'degraded', database: 'disconnected' }),
    );

    await expect(
      client.request('GET', '/health', undefined, { acceptStatus: [503] }),
    ).resolves.toEqual({ status: 'degraded', database: 'disconnected' });
  });
});

describe('HTTP errors', () => {
  it('turns {"error": ...} into an ApiError with the backend message', async () => {
    const { client } = setup(reply(404, { error: 'Device not found' }));

    const error = await rejection(client.request('GET', '/api/v1/devices/d1'));

    expect(error.kind).toBe('http');
    expect(error.status).toBe(404);
    expect(error.message).toBe('Device not found');
    expect(error.body).toEqual({ error: 'Device not found' });
    expect(error.retryAfterSeconds).toBeNull();
    expect(error.method).toBe('GET');
    expect(error.path).toBe('/api/v1/devices/d1');
    expect(error.isNotFound).toBe(true);
    expect(error.name).toBe('ApiError');
    expect(error).toBeInstanceOf(Error);
  });

  it('keeps validation messages from 400 responses', async () => {
    const { client } = setup(
      reply(400, {
        error: 'radius_m must be greater than 0 and at most 100000',
      }),
    );

    await expect(client.request('POST', '/z', {})).rejects.toMatchObject({
      kind: 'http',
      status: 400,
      message: 'radius_m must be greater than 0 and at most 100000',
    });
  });

  it.each([
    ['9', 9],
    [' 15 ', 15],
    ['Wed, 23 Dec 2026 10:00:00 GMT', null],
    ['-1', null],
    ['', null],
  ])('reads Retry-After: %j as %j seconds', async (header, seconds) => {
    const { client } = setup(
      reply(429, { error: 'Wait' }, { 'retry-after': header }),
    );
    const error = await rejection(client.request('POST', '/ring'));
    expect(error.retryAfterSeconds).toBe(seconds);
  });

  it('falls back to "HTTP <status>" for a body without an error message', async () => {
    const { client } = setup(reply(502, '<html>Bad gateway</html>'));

    const error = await rejection(client.request('GET', '/health'));

    expect(error.message).toBe('HTTP 502');
    expect(error.status).toBe(502);
    expect(error.body).toBeNull();
  });
});

describe('401 handling', () => {
  it('calls onUnauthorized handlers and still rejects', async () => {
    const { client } = setup(reply(401, { error: 'Authentication required' }));
    const handler = jest.fn<void, [UnauthorizedEvent]>();
    client.onUnauthorized(handler);
    client.setAuthToken('pts_expired');

    const error = await rejection(client.request('GET', '/api/v1/auth/me'));

    expect(error.isUnauthorized).toBe(true);
    expect(error.message).toBe('Authentication required');
    expect(handler).toHaveBeenCalledTimes(1);
    expect(handler).toHaveBeenCalledWith({
      method: 'GET',
      path: '/api/v1/auth/me',
      error,
    });
  });

  it('stops calling a handler once it is unregistered', async () => {
    const { client } = setup(reply(401, {}), reply(401, {}));
    const handler = jest.fn();
    const unsubscribe = client.onUnauthorized(handler);
    client.setAuthToken('pts_expired');

    await rejection(client.request('GET', '/a'));
    unsubscribe();
    await rejection(client.request('GET', '/a'));

    expect(handler).toHaveBeenCalledTimes(1);
  });

  it('does not fire for a request sent without a token', async () => {
    const { client } = setup(reply(401, { error: 'Authentication required' }));
    const handler = jest.fn();
    client.onUnauthorized(handler);

    await rejection(client.request('GET', '/api/v1/auth/me'));

    expect(handler).not.toHaveBeenCalled();
  });

  it('does not fire when the token changed while the request was in flight', async () => {
    let answer: (() => void) | undefined;
    const { client } = setup(
      () =>
        new Promise(resolve => {
          answer = () => resolve(reply(401, {}));
        }),
    );
    const handler = jest.fn();
    client.onUnauthorized(handler);
    client.setAuthToken('pts_old');

    const pending = client.request('GET', '/api/v1/devices');
    await Promise.resolve();
    client.setAuthToken('pts_new');
    answer?.();

    await rejection(pending);
    expect(handler).not.toHaveBeenCalled();
  });

  it('does not let a throwing handler replace the ApiError', async () => {
    const consoleError = jest
      .spyOn(console, 'error')
      .mockImplementation(() => {});
    try {
      const { client } = setup(reply(401, {}));
      const second = jest.fn();
      const bug = new Error('handler bug');
      client.onUnauthorized(() => {
        throw bug;
      });
      client.onUnauthorized(second);
      client.setAuthToken('pts_x');

      const error = await rejection(client.request('GET', '/a'));

      expect(error.status).toBe(401);
      expect(second).toHaveBeenCalledTimes(1);
      expect(consoleError).toHaveBeenCalledWith(
        'onUnauthorized handler failed',
        bug,
      );
    } finally {
      consoleError.mockRestore();
    }
  });
});

describe('network failures', () => {
  it('wraps a rejected fetch as a network ApiError with status 0', async () => {
    const cause = new TypeError('Network request failed');
    const { client } = setup(cause);

    const error = await rejection(client.request('GET', '/health'));

    expect(error.kind).toBe('network');
    expect(error.status).toBe(0);
    expect(error.isConnectivity).toBe(true);
    expect(error.message).toContain('Network request failed');
    expect(error.cause).toBe(cause);
  });

  it('times out and aborts the underlying request', async () => {
    const { client, last } = setup(hang);

    const error = await rejection(
      client.request('GET', '/slow', undefined, { timeoutMs: 5 }),
    );

    expect(error.kind).toBe('timeout');
    expect(error.status).toBe(0);
    expect(error.isConnectivity).toBe(true);
    expect(last().signal.aborted).toBe(true);
  });

  it('tells the network failure handlers when no response arrived', async () => {
    const { client } = setup(
      new TypeError('Network request failed'),
      hang,
      reply(500, { error: 'Internal server error' }),
      new TypeError('Network request failed'),
    );
    const handler = jest.fn();
    const remove = client.onNetworkFailure(handler);

    await rejection(client.request('GET', '/x'));
    expect(handler).toHaveBeenCalledTimes(1);
    await rejection(
      client.request('GET', '/slow', undefined, { timeoutMs: 5 }),
    );
    expect(handler).toHaveBeenCalledTimes(2);
    await rejection(client.request('GET', '/x'));
    expect(handler).toHaveBeenCalledTimes(2);

    remove();
    await rejection(client.request('GET', '/x'));
    expect(handler).toHaveBeenCalledTimes(2);
  });

  it('reports a caller abort as aborted, not as a network failure', async () => {
    const { client } = setup(hang);
    const controller = new AbortController();

    const pending = client.request('GET', '/slow', undefined, {
      signal: controller.signal,
    });
    controller.abort();
    const error = await rejection(pending);

    expect(error.kind).toBe('aborted');
    expect(error.isConnectivity).toBe(false);
  });

  it('does not send a request whose signal is already aborted', async () => {
    const { client, fetchImpl } = setup();
    const controller = new AbortController();
    controller.abort();

    const error = await rejection(
      client.request('GET', '/x', undefined, { signal: controller.signal }),
    );

    expect(error.kind).toBe('aborted');
    expect(fetchImpl).not.toHaveBeenCalled();
  });
});

describe('buildQuery', () => {
  it('is empty without parameters', () => {
    expect(buildQuery(undefined)).toBe('');
    expect(buildQuery({})).toBe('');
    expect(buildQuery({ a: undefined, b: null })).toBe('');
  });

  it('encodes keys and values and keeps booleans and numbers', () => {
    expect(
      buildQuery({
        from: '2026-12-22T10:00:00+01:00',
        q: 'a b&c',
        lost_only: true,
        limit: 50,
        skip: undefined,
      }),
    ).toBe(
      '?from=2026-12-22T10%3A00%3A00%2B01%3A00&q=a%20b%26c&lost_only=true&limit=50',
    );
  });
});

describe('default client', () => {
  const originalFetch = globalThis.fetch;
  afterEach(() => {
    globalThis.fetch = originalFetch;
  });

  it('uses the global fetch and the configured base URL', async () => {
    const fetchMock = jest.fn(async () => reply(200, { status: 'ok' }));
    globalThis.fetch = fetchMock as unknown as typeof fetch;
    // Imported here so the module-level client is created under this test.
    const { request, setAuthToken } = require('../src/api/client');
    const { config } = require('../src/config');

    setAuthToken('pts_default');
    try {
      await expect(request('GET', '/health')).resolves.toEqual({
        status: 'ok',
      });
    } finally {
      setAuthToken(null);
    }

    expect(fetchMock).toHaveBeenCalledWith(
      `${config.apiBaseUrl}/health`,
      expect.objectContaining({
        method: 'GET',
        headers: {
          Accept: 'application/json',
          Authorization: 'Bearer pts_default',
        },
      }),
    );
  });
});
