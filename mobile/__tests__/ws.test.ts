import {
  accountFeedUrl,
  backoffDelay,
  isUnauthorizedHandshake,
  LiveSocketClient,
  parseWsEvent,
  reportsFeedUrl,
  type ConnectionStatus,
  type LiveSocketOptions,
  type WsEvent,
} from '../src/api/ws';
import { LIVE_SOCKET_PING } from '../src/domain/types';
import { FakeAppState, fakeSockets } from '../test-utils/fakeWebSocket';

const URL = 'ws://10.0.2.2:8080/api/v1/ws';
const TOKEN = `pts_${'1a'.repeat(32)}`;
const OTHER_TOKEN = `pts_${'2b'.repeat(32)}`;
const DEVICE = '3f2b8f6e-1c1a-4c3e-9a7e-0c9b1f2d4e5a';

function setup(options: Partial<LiveSocketOptions> = {}) {
  const sockets = fakeSockets();
  const appState = new FakeAppState();
  const client = new LiveSocketClient({
    url: URL,
    createSocket: sockets.createSocket,
    appState,
    heartbeatIntervalMs: 0,
    random: () => 0,
    ...options,
  });
  const statuses: ConnectionStatus[] = [];
  client.onStatusChange(status => statuses.push(status));
  const events: WsEvent[] = [];
  client.subscribe(event => events.push(event));
  return { client, appState, statuses, events, ...sockets };
}

beforeEach(() => {
  jest.useFakeTimers();
});

afterEach(() => {
  jest.useRealTimers();
});

describe('parseWsEvent', () => {
  it('parses every frame type the backend sends', () => {
    const frames = [
      { type: 'connected' },
      { type: 'pong' },
      { type: 'device_deleted', device_id: DEVICE },
      { type: 'safe_zone_deleted', device_id: DEVICE, safe_zone_id: 'z' },
      { type: 'community_pet_removed', pet_id: 'p' },
      { type: 'community_report_created', report: { id: 'r' } },
      { type: 'community_report_updated', report: { id: 'r' } },
      {
        type: 'community_report_resolved',
        report_id: 'r',
        status: 'reunited',
      },
      { type: 'community_report_update_added', report_id: 'r', update: {} },
    ];
    for (const frame of frames) {
      expect(parseWsEvent(JSON.stringify(frame))).toEqual(frame);
    }
  });

  it('drops malformed frames and unknown types', () => {
    for (const data of [
      'not json',
      '',
      '[]',
      'null',
      '"connected"',
      '{"type": 1}',
      '{"no_type": true}',
      '{"type": "telemetry_created"}',
      '{"type": "device_config_updated"}',
      undefined,
      42,
      new ArrayBuffer(4),
    ]) {
      expect(parseWsEvent(data)).toBeNull();
    }
  });
});

describe('helpers', () => {
  it('backoff doubles from 1 s and caps at 30 s', () => {
    const delays = Array.from({ length: 8 }, (_, attempt) =>
      backoffDelay(attempt, () => 0),
    );
    expect(delays).toEqual([
      1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000,
    ]);
    // Huge attempt counts do not overflow.
    expect(backoffDelay(10_000, () => 0)).toBe(30000);
  });

  it('jitter shortens a delay by at most 20 %, never below 1 s', () => {
    expect(backoffDelay(0, () => 0.999)).toBe(1000);
    expect(backoffDelay(3, () => 0.5)).toBe(7200);
    expect(backoffDelay(9, () => 0.999)).toBeGreaterThanOrEqual(24000);
  });

  it('builds the account feed URL', () => {
    expect(accountFeedUrl('wss://api.example.com/')).toBe(
      'wss://api.example.com/api/v1/ws',
    );
    expect(accountFeedUrl('ws://10.0.2.2:8080')).toBe(URL);
    expect(reportsFeedUrl('wss://api.example.com/')).toBe(
      'wss://api.example.com/api/v1/community/ws',
    );
  });

  it('recognises a 401 handshake from OkHttp and SocketRocket', () => {
    expect(
      isUnauthorizedHandshake(
        "Expected HTTP 101 response but was '401 Unauthorized'",
      ),
    ).toBe(true);
    expect(
      isUnauthorizedHandshake('Received bad response code from server: 401.'),
    ).toBe(true);
    expect(isUnauthorizedHandshake('Connection reset')).toBe(false);
    expect(isUnauthorizedHandshake('port 4010 refused')).toBe(false);
    expect(isUnauthorizedHandshake(undefined)).toBe(false);
  });
});

describe('LiveSocketClient', () => {
  it('connects with the Bearer token and dispatches typed events', () => {
    const { client, createSocket, last, statuses, events } = setup();

    expect(client.getStatus()).toBe('disconnected');
    client.connect(TOKEN);
    expect(createSocket).toHaveBeenCalledWith(URL, TOKEN);
    expect(client.getStatus()).toBe('connecting');

    last().accept();
    expect(client.getStatus()).toBe('connected');
    expect(statuses).toEqual(['connecting', 'connected']);

    last().receive({ type: 'device_deleted', device_id: DEVICE });
    last().receive('garbage');
    last().receive({ type: 'something_new', x: 1 });
    expect(events).toEqual([
      { type: 'connected' },
      { type: 'device_deleted', device_id: DEVICE },
    ]);
  });

  it('the default factory passes the Authorization header to React Native', () => {
    const WebSocketMock = jest.fn(() => ({ close: jest.fn() }));
    const original = globalThis.WebSocket;
    globalThis.WebSocket = WebSocketMock as unknown as typeof WebSocket;
    try {
      const client = new LiveSocketClient({ url: URL, appState: null });
      client.connect(TOKEN);
      expect(WebSocketMock).toHaveBeenCalledWith(URL, null, {
        headers: { Authorization: `Bearer ${TOKEN}` },
      });
      client.disconnect();
    } finally {
      globalThis.WebSocket = original;
    }
  });

  it('reconnects with exponential backoff, capped at 30 s', () => {
    const { client, sockets, last, statuses } = setup();
    client.connect(TOKEN);
    last().accept();

    last().fail();
    expect(client.getStatus()).toBe('reconnecting');

    const expected = [1000, 2000, 4000, 8000, 16000, 30000, 30000];
    for (const delay of expected) {
      const count = sockets.length;
      jest.advanceTimersByTime(delay - 1);
      expect(sockets).toHaveLength(count);
      jest.advanceTimersByTime(1);
      expect(sockets).toHaveLength(count + 1);
      expect(client.getStatus()).toBe('reconnecting');
      last().fail();
    }
    expect(statuses.slice(0, 3)).toEqual([
      'connecting',
      'connected',
      'reconnecting',
    ]);
  });

  it('resets the backoff once a connection opens', () => {
    const { client, sockets, last } = setup();
    client.connect(TOKEN);
    last().fail();
    jest.advanceTimersByTime(1000);
    last().fail();
    jest.advanceTimersByTime(2000);
    last().accept();
    expect(client.getStatus()).toBe('connected');

    last().fail();
    const count = sockets.length;
    jest.advanceTimersByTime(1000);
    expect(sockets).toHaveLength(count + 1);
  });

  it('a first connection that never opened retries as "reconnecting"', () => {
    const { client, last, statuses } = setup();
    client.connect(TOKEN);
    last().fail('Failed to connect');
    jest.advanceTimersByTime(1000);
    expect(statuses).toEqual(['connecting', 'reconnecting']);
  });

  it('disconnect closes the socket and stops reconnecting', () => {
    const { client, sockets, last, events } = setup();
    client.connect(TOKEN);
    const socket = last();
    socket.accept();

    client.disconnect();
    expect(socket.closedWith).toBe(1000);
    expect(client.getStatus()).toBe('disconnected');

    // A late frame or close of the old socket changes nothing.
    socket.onmessage?.({ data: '{"type":"pong"}' });
    jest.advanceTimersByTime(60_000);
    expect(sockets).toHaveLength(1);
    expect(events).toEqual([{ type: 'connected' }]);
  });

  it('disconnect cancels a pending reconnect', () => {
    const { client, sockets, last } = setup();
    client.connect(TOKEN);
    last().fail();
    client.disconnect();
    jest.advanceTimersByTime(60_000);
    expect(sockets).toHaveLength(1);
    expect(client.getStatus()).toBe('disconnected');
  });

  it('a new token replaces the connection; the same token is a no-op', () => {
    const { client, sockets, last } = setup();
    client.connect(TOKEN);
    const first = last();
    first.accept();

    client.connect(TOKEN);
    expect(sockets).toHaveLength(1);

    client.connect(OTHER_TOKEN);
    expect(first.closedWith).toBe(1000);
    expect(sockets).toHaveLength(2);
    expect(last().token).toBe(OTHER_TOKEN);
  });

  it('connect skips the remaining backoff', () => {
    const { client, sockets, last } = setup();
    client.connect(TOKEN);
    last().fail();
    expect(client.getStatus()).toBe('reconnecting');

    client.connect(TOKEN);
    expect(sockets).toHaveLength(2);
    jest.advanceTimersByTime(1000);
    expect(sockets).toHaveLength(2);
  });

  describe('app state', () => {
    it('closes in the background and reconnects at once in the foreground', () => {
      const { client, appState, sockets, last } = setup();
      client.connect(TOKEN);
      const socket = last();
      socket.accept();

      appState.change('background');
      expect(socket.closedWith).toBe(1000);
      expect(client.getStatus()).toBe('disconnected');
      jest.advanceTimersByTime(120_000);
      expect(sockets).toHaveLength(1);

      appState.change('active');
      expect(sockets).toHaveLength(2);
      expect(client.getStatus()).toBe('reconnecting');
      last().accept();
      expect(client.getStatus()).toBe('connected');
    });

    it('the foreground cuts a long backoff short', () => {
      const { client, appState, sockets, last } = setup();
      client.connect(TOKEN);
      for (let i = 0; i < 5; i++) {
        last().fail();
        jest.runOnlyPendingTimers();
      }
      last().fail(); // Now waiting 30 s.
      const count = sockets.length;

      appState.change('inactive');
      expect(sockets).toHaveLength(count);
      appState.change('active');
      expect(sockets).toHaveLength(count + 1);

      // And the backoff starts over.
      last().fail();
      jest.advanceTimersByTime(1000);
      expect(sockets).toHaveLength(count + 2);
    });

    it('does not reconnect while connected when the app becomes active', () => {
      const { client, appState, sockets, last } = setup();
      client.connect(TOKEN);
      last().accept();
      appState.change('inactive');
      appState.change('active');
      expect(sockets).toHaveLength(1);
      expect(client.getStatus()).toBe('connected');
    });

    it('waits for the foreground when started in the background', () => {
      const { client, appState, sockets } = setup();
      appState.currentState = 'background';
      client.connect(TOKEN);
      expect(sockets).toHaveLength(0);
      expect(client.getStatus()).toBe('disconnected');

      appState.change('active');
      expect(sockets).toHaveLength(1);
    });

    it('ignores app state when disconnected, and stops listening', () => {
      const { client, appState, sockets } = setup();
      client.connect(TOKEN);
      expect(appState.listenerCount).toBe(1);
      client.disconnect();
      expect(appState.listenerCount).toBe(0);
      appState.change('background');
      appState.change('active');
      expect(sockets).toHaveLength(1);
    });
  });

  describe('reconnect()', () => {
    it('skips the backoff, and starts it over', () => {
      const { client, sockets, last } = setup();
      client.connect(TOKEN);
      for (let i = 0; i < 5; i++) {
        last().fail();
        jest.runOnlyPendingTimers();
      }
      last().fail(); // Now waiting 30 s.
      const count = sockets.length;

      client.reconnect();
      expect(sockets).toHaveLength(count + 1);
      last().fail();
      jest.advanceTimersByTime(1000);
      expect(sockets).toHaveLength(count + 2);
    });

    it('replaces a connection that still looks open', () => {
      const { client, sockets, last } = setup();
      client.connect(TOKEN);
      const old = last();
      old.accept();
      client.reconnect();
      expect(old.closedWith).toBe(1000);
      expect(sockets).toHaveLength(2);
      expect(client.getStatus()).toBe('reconnecting');
    });

    it('does nothing signed out or in the background', () => {
      const { client, appState, sockets } = setup();
      client.reconnect();
      expect(sockets).toHaveLength(0);

      client.connect(TOKEN);
      appState.change('background');
      client.reconnect();
      expect(sockets).toHaveLength(1);
      expect(client.getStatus()).toBe('disconnected');
    });
  });

  describe('a 401 handshake', () => {
    it('notifies once and retries only after 30 s', () => {
      const { client, sockets, last } = setup();
      const unauthorized = jest.fn();
      client.onUnauthorized(unauthorized);
      client.connect(TOKEN);

      last().refuse401();
      expect(unauthorized).toHaveBeenCalledTimes(1);
      expect(client.getStatus()).toBe('reconnecting');

      jest.advanceTimersByTime(29_999);
      expect(sockets).toHaveLength(1);
      jest.advanceTimersByTime(1);
      expect(sockets).toHaveLength(2);
    });

    it('stops for good when a listener disconnects (signed out)', () => {
      const { client, sockets, last } = setup();
      client.onUnauthorized(() => client.disconnect());
      client.connect(TOKEN);
      last().refuse401();
      expect(client.getStatus()).toBe('disconnected');
      jest.advanceTimersByTime(120_000);
      expect(sockets).toHaveLength(1);
    });

    it('is also recognised from the close reason', () => {
      const { client, last } = setup();
      const unauthorized = jest.fn();
      client.onUnauthorized(unauthorized);
      client.connect(TOKEN);
      last().onclose?.({
        code: 1006,
        reason: 'Received bad response code from server: 401.',
      });
      expect(unauthorized).toHaveBeenCalledTimes(1);
    });
  });

  describe('heartbeat', () => {
    it('pings every interval while frames keep arriving', () => {
      const { client, last } = setup({ heartbeatIntervalMs: 25_000 });
      client.connect(TOKEN);
      const socket = last();
      socket.accept();

      jest.advanceTimersByTime(25_000);
      expect(socket.sent).toEqual([LIVE_SOCKET_PING]);
      socket.receive({ type: 'pong' });
      jest.advanceTimersByTime(25_000);
      socket.receive({ type: 'pong' });
      jest.advanceTimersByTime(25_000);
      expect(socket.sent).toEqual([
        LIVE_SOCKET_PING,
        LIVE_SOCKET_PING,
        LIVE_SOCKET_PING,
      ]);
      expect(socket.closedByClient).toBe(false);
    });

    it('replaces a connection that stays silent for two intervals', () => {
      const { client, sockets, last } = setup({ heartbeatIntervalMs: 25_000 });
      client.connect(TOKEN);
      const socket = last();
      socket.accept();

      jest.advanceTimersByTime(75_000);
      expect(socket.closedWith).toBe(1000);
      expect(client.getStatus()).toBe('reconnecting');
      jest.advanceTimersByTime(1000);
      expect(sockets).toHaveLength(2);
    });

    it('stops with the connection', () => {
      const { client, last } = setup({ heartbeatIntervalMs: 25_000 });
      client.connect(TOKEN);
      const socket = last();
      socket.accept();
      client.disconnect();
      jest.advanceTimersByTime(100_000);
      expect(socket.sent).toEqual([]);
    });
  });

  it('a failing listener neither breaks others nor the socket', () => {
    const error = jest.spyOn(console, 'error').mockImplementation(() => {});
    const { client, last, events } = setup();
    client.subscribe(() => {
      throw new Error('boom');
    });
    client.connect(TOKEN);
    last().accept();
    last().receive({ type: 'pong' });
    expect(events).toEqual([{ type: 'connected' }, { type: 'pong' }]);
    expect(client.getStatus()).toBe('connected');
    expect(error).toHaveBeenCalled();
    error.mockRestore();
  });

  it('unsubscribed listeners get nothing', () => {
    const { client, last } = setup();
    const listener = jest.fn();
    const statusListener = jest.fn();
    client.subscribe(listener)();
    client.onStatusChange(statusListener)();
    client.connect(TOKEN);
    last().accept();
    expect(listener).not.toHaveBeenCalled();
    expect(statusListener).not.toHaveBeenCalled();
  });
});
