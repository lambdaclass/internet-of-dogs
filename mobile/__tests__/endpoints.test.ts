import { createApiClient } from '../src/api/client';
import { createApi, type Api } from '../src/api/endpoints';
import type {
  CircleSafeZone,
  HealthStatus,
  MobilePushToken,
  RingResponse,
  SessionResponse,
} from '../src/domain/types';
import { reply, scriptedFetch } from '../test-utils/fetch';
import { device as petDevice } from '../test-utils/fixtures';
import { CODE_VERIFIER } from '../test-utils/services';

const BASE = 'http://10.0.2.2:8080';
const DEVICE = '3f2b8f6e-1c1a-4c3e-9a7e-0c9b1f2d4e5a';
const ZONE = '9d6a1c2e-7b44-4f0e-8a31-5e2f6c7d8b90';
const ALERT = 'c4e1f2a3-b5d6-47e8-9f01-a2b3c4d5e6f7';
const REPORT = 'b7a6c5d4-e3f2-4a1b-8c9d-0e1f2a3b4c5d';
const TOKEN_ID = '0e1d2c3b-4a59-4687-b7c6-d5e4f3a2b1c0';
const MOBILE_CODE = `ptm_${'ab'.repeat(32)}`;

function setup(...replies: Parameters<typeof scriptedFetch>) {
  const fetch = scriptedFetch(...replies);
  const api = createApi(
    createApiClient({ baseUrl: BASE, fetchImpl: fetch.fetchImpl }),
  );
  return { api, ...fetch };
}

type Call = [
  name: string,
  invoke: (api: Api) => Promise<unknown>,
  method: string,
  path: string,
  body?: unknown,
];

// Every endpoint: method, path (after the base URL, query included) and JSON body.
const calls: Call[] = [
  ['health', api => api.health(), 'GET', '/health'],
  ['providers', api => api.providers(), 'GET', '/api/v1/auth/providers'],
  ['me', api => api.me(), 'GET', '/api/v1/auth/me'],
  [
    'patchMe',
    api => api.patchMe({ community_handle: 'luna_and_ana' }),
    'PATCH',
    '/api/v1/auth/me',
    { community_handle: 'luna_and_ana' },
  ],
  [
    'patchMe (clear)',
    api => api.patchMe({ community_handle: null }),
    'PATCH',
    '/api/v1/auth/me',
    { community_handle: null },
  ],
  ['logout', api => api.logout(), 'POST', '/api/v1/auth/logout'],
  [
    'demoAccounts',
    api => api.demoAccounts(),
    'GET',
    '/api/v1/auth/demo-accounts',
  ],
  [
    'demoLogin',
    api => api.demoLogin({ email: 'ana@demo.local' }),
    'POST',
    '/api/v1/auth/demo-login',
    { email: 'ana@demo.local' },
  ],
  [
    'devSession',
    api => api.devSession({ email: 'dev@example.com', display_name: 'Dev' }),
    'POST',
    '/api/v1/auth/dev-session',
    { email: 'dev@example.com', display_name: 'Dev' },
  ],
  [
    'exchangeMobileOAuthCode',
    api =>
      api.exchangeMobileOAuthCode({
        code: MOBILE_CODE,
        code_verifier: CODE_VERIFIER,
      }),
    'POST',
    '/api/v1/auth/oauth/mobile-exchange',
    { code: MOBILE_CODE, code_verifier: CODE_VERIFIER },
  ],
  ['listDevices', api => api.listDevices(), 'GET', '/api/v1/devices'],
  [
    'getDevice',
    api => api.getDevice(DEVICE),
    'GET',
    `/api/v1/devices/${DEVICE}`,
  ],
  [
    'createDevice',
    api =>
      api.createDevice({
        name: 'Luna',
        hardware_id: 'IMEI-861234567890123',
        map_visibility: 'private',
      }),
    'POST',
    '/api/v1/devices',
    {
      name: 'Luna',
      hardware_id: 'IMEI-861234567890123',
      map_visibility: 'private',
    },
  ],
  [
    'deleteDevice',
    api => api.deleteDevice(DEVICE),
    'DELETE',
    `/api/v1/devices/${DEVICE}`,
  ],
  [
    'rotateDeviceToken',
    api => api.rotateDeviceToken(DEVICE),
    'POST',
    `/api/v1/devices/${DEVICE}/rotate-token`,
  ],
  [
    'getDeviceConfig',
    api => api.getDeviceConfig(DEVICE),
    'GET',
    `/api/v1/devices/${DEVICE}/config`,
  ],
  [
    'patchDeviceConfig',
    api =>
      api.patchDeviceConfig(DEVICE, {
        tracking_mode: 'live',
        live_interval_s: 30,
      }),
    'PATCH',
    `/api/v1/devices/${DEVICE}/config`,
    { tracking_mode: 'live', live_interval_s: 30 },
  ],
  [
    'patchSharing',
    api =>
      api.patchSharing(DEVICE, {
        map_visibility: 'community',
        approximate_location: false,
      }),
    'PATCH',
    `/api/v1/devices/${DEVICE}/sharing`,
    { map_visibility: 'community', approximate_location: false },
  ],
  [
    'markLost (default TTL)',
    api => api.markLost(DEVICE),
    'POST',
    `/api/v1/devices/${DEVICE}/lost`,
  ],
  [
    'markLost (ttl_hours)',
    api => api.markLost(DEVICE, { ttl_hours: 72 }),
    'POST',
    `/api/v1/devices/${DEVICE}/lost`,
    { ttl_hours: 72 },
  ],
  [
    'clearLost',
    api => api.clearLost(DEVICE),
    'DELETE',
    `/api/v1/devices/${DEVICE}/lost`,
  ],
  [
    'patchFavorite',
    api => api.patchFavorite(DEVICE, { is_favorite: true }),
    'PATCH',
    `/api/v1/devices/${DEVICE}/favorite`,
    { is_favorite: true },
  ],
  [
    'patchFavorite (remove)',
    api => api.patchFavorite(DEVICE, { is_favorite: false }),
    'PATCH',
    `/api/v1/devices/${DEVICE}/favorite`,
    { is_favorite: false },
  ],
  [
    'ringDevice',
    api => api.ringDevice(DEVICE),
    'POST',
    `/api/v1/devices/${DEVICE}/ring`,
  ],
  [
    'latestTelemetry',
    api => api.latestTelemetry(DEVICE),
    'GET',
    `/api/v1/devices/${DEVICE}/latest`,
  ],
  [
    'history',
    api => api.history(DEVICE),
    'GET',
    `/api/v1/devices/${DEVICE}/history`,
  ],
  [
    'listZones',
    api => api.listZones(DEVICE),
    'GET',
    `/api/v1/devices/${DEVICE}/safe-zones`,
  ],
  [
    'patchZone',
    api => api.patchZone(DEVICE, ZONE, { active: false }),
    'PATCH',
    `/api/v1/devices/${DEVICE}/safe-zones/${ZONE}`,
    { active: false },
  ],
  [
    'deleteZone',
    api => api.deleteZone(DEVICE, ZONE),
    'DELETE',
    `/api/v1/devices/${DEVICE}/safe-zones/${ZONE}`,
  ],
  [
    'listAlerts',
    api => api.listAlerts(DEVICE),
    'GET',
    `/api/v1/devices/${DEVICE}/alerts`,
  ],
  [
    'ackAlert',
    api => api.ackAlert(DEVICE, ALERT),
    'POST',
    `/api/v1/devices/${DEVICE}/alerts/${ALERT}/ack`,
  ],
  [
    'communityPets',
    api => api.communityPets(),
    'GET',
    '/api/v1/community/pets',
  ],
  [
    'listCommunityReports',
    api => api.listCommunityReports(),
    'GET',
    '/api/v1/community/reports',
  ],
  [
    'createCommunityReport',
    api =>
      api.createCommunityReport({
        kind: 'found',
        size: 'small',
        colors: 'White',
        custody_state: 'with_finder',
        description: 'Friendly',
        latitude: -34.6,
        longitude: -58.4,
        observed_at: '2026-12-23T12:00:00Z',
      }),
    'POST',
    '/api/v1/community/reports',
    {
      kind: 'found',
      size: 'small',
      colors: 'White',
      custody_state: 'with_finder',
      description: 'Friendly',
      latitude: -34.6,
      longitude: -58.4,
      observed_at: '2026-12-23T12:00:00Z',
    },
  ],
  [
    'getCommunityReport',
    api => api.getCommunityReport(REPORT),
    'GET',
    `/api/v1/community/reports/${REPORT}`,
  ],
  [
    'updateCommunityReport',
    api =>
      api.updateCommunityReport(REPORT, {
        breed: null,
        latitude: -34.61,
        longitude: -58.39,
      }),
    'PATCH',
    `/api/v1/community/reports/${REPORT}`,
    { breed: null, latitude: -34.61, longitude: -58.39 },
  ],
  [
    'resolveCommunityReport',
    api => api.resolveCommunityReport(REPORT),
    'POST',
    `/api/v1/community/reports/${REPORT}/resolve`,
  ],
  [
    'addCommunityReportUpdate (comment)',
    api =>
      api.addCommunityReportUpdate(REPORT, {
        kind: 'comment',
        body: 'Shared it',
        author_name: null,
      }),
    'POST',
    `/api/v1/community/reports/${REPORT}/updates`,
    { kind: 'comment', body: 'Shared it', author_name: null },
  ],
  [
    'addCommunityReportUpdate (sighting)',
    api =>
      api.addCommunityReportUpdate(REPORT, {
        kind: 'sighting',
        body: 'Running north',
        author_name: 'Ana',
        latitude: -34.61,
        longitude: -58.39,
        observed_at: '2026-12-28T12:00:00Z',
      }),
    'POST',
    `/api/v1/community/reports/${REPORT}/updates`,
    {
      kind: 'sighting',
      body: 'Running north',
      author_name: 'Ana',
      latitude: -34.61,
      longitude: -58.39,
      observed_at: '2026-12-28T12:00:00Z',
    },
  ],
  // The server reads no body, so none is sent: there are no reasons.
  [
    'flagCommunityReport',
    api => api.flagCommunityReport(REPORT),
    'POST',
    `/api/v1/community/reports/${REPORT}/flag`,
  ],
  [
    'listMobileTokens',
    api => api.listMobileTokens(),
    'GET',
    '/api/v1/push/mobile-tokens',
  ],
  [
    'deleteMobileToken',
    api => api.deleteMobileToken(TOKEN_ID),
    'DELETE',
    `/api/v1/push/mobile-tokens/${TOKEN_ID}`,
  ],
];

// Endpoints whose bodies need their own tests (see below) instead of a table row.
const testedSeparately = ['createZone', 'createMobileToken'];

it('the table covers every endpoint', () => {
  const { api } = setup();
  const covered = new Set([
    ...calls.map(([name]) => name.split(' ')[0]),
    ...testedSeparately,
  ]);
  expect(Object.keys(api).filter(name => !covered.has(name))).toEqual([]);
});

describe.each(calls)('%s', (_name, invoke, method, path, body) => {
  it(`sends ${method} ${path}`, async () => {
    const { api, last } = setup();

    await invoke(api);

    expect(last().method).toBe(method);
    expect(last().url).toBe(`${BASE}${path}`);
    expect(last().json).toEqual(body);
    if (body === undefined) {
      expect(last().headers).not.toHaveProperty('Content-Type');
    } else {
      expect(last().headers['Content-Type']).toBe('application/json');
    }
  });
});

describe('path parameters', () => {
  it('URL-encodes device, zone, alert, token and report ids', async () => {
    const { api, sent } = setup();

    await api.getDevice('a/b?c#d');
    await api.patchZone('dev 1', 'zone/2', { name: 'Yard' });
    await api.ackAlert('../x', 'al%ert');
    await api.deleteMobileToken('t&k');
    await api.getCommunityReport('r?1');
    await api.updateCommunityReport('r/0', { colors: 'Black' });
    await api.resolveCommunityReport('r/1');
    await api.addCommunityReportUpdate('r/2', { kind: 'comment', body: 'Hi' });
    await api.flagCommunityReport('r?3');

    expect(sent.map(request => request.url.slice(BASE.length))).toEqual([
      '/api/v1/devices/a%2Fb%3Fc%23d',
      '/api/v1/devices/dev%201/safe-zones/zone%2F2',
      '/api/v1/devices/..%2Fx/alerts/al%25ert/ack',
      '/api/v1/push/mobile-tokens/t%26k',
      '/api/v1/community/reports/r%3F1',
      '/api/v1/community/reports/r%2F0',
      '/api/v1/community/reports/r%2F1/resolve',
      '/api/v1/community/reports/r%2F2/updates',
      '/api/v1/community/reports/r%3F3/flag',
    ]);
  });
});

describe('query parameters', () => {
  it('history: from/to as RFC 3339 strings (encoded) and limit', async () => {
    const { api, last } = setup();

    await api.history(DEVICE, {
      from: '2026-12-21T10:00:00+01:00',
      to: '2026-12-22T10:00:00Z',
      limit: 5000,
    });

    expect(last().url).toBe(
      `${BASE}/api/v1/devices/${DEVICE}/history` +
        '?from=2026-12-21T10%3A00%3A00%2B01%3A00&to=2026-12-22T10%3A00%3A00Z&limit=5000',
    );
  });

  it('history: Date bounds are sent as ISO strings, unset ones left out', async () => {
    const { api, last } = setup();

    await api.history(DEVICE, {
      from: new Date(Date.UTC(2026, 11, 22, 8, 30)),
    });

    expect(last().url).toBe(
      `${BASE}/api/v1/devices/${DEVICE}/history?from=2026-12-22T08%3A30%3A00.000Z`,
    );
  });

  it('alerts: limit', async () => {
    const { api, last } = setup();

    await api.listAlerts(DEVICE, { limit: 10 });

    expect(last().url).toBe(`${BASE}/api/v1/devices/${DEVICE}/alerts?limit=10`);
  });

  it('community pets: lost_only, limit and a bounding box', async () => {
    const { api, last } = setup();

    await api.communityPets({
      lost_only: true,
      limit: 100,
      area: { min_lat: -34.7, max_lat: -34.5, min_lng: -58.6, max_lng: -58.3 },
    });

    expect(last().url).toBe(
      `${BASE}/api/v1/community/pets?lost_only=true&limit=100` +
        '&min_lat=-34.7&max_lat=-34.5&min_lng=-58.6&max_lng=-58.3',
    );
  });

  it('community pets: a circle', async () => {
    const { api, last } = setup();

    await api.communityPets({
      area: { lat: 51.5, lng: -0.12, radius_m: 2500 },
    });

    expect(last().url).toBe(
      `${BASE}/api/v1/community/pets?lat=51.5&lng=-0.12&radius_m=2500`,
    );
  });

  it('community pets: lost_only=false is sent explicitly', async () => {
    const { api, last } = setup();

    await api.communityPets({ lost_only: false });

    expect(last().url).toBe(`${BASE}/api/v1/community/pets?lost_only=false`);
  });

  it('community reports: kind, limit and a bounding box', async () => {
    const { api, last } = setup();

    await api.listCommunityReports({
      kind: 'lost',
      limit: 200,
      area: { min_lat: -34.7, max_lat: -34.5, min_lng: -58.6, max_lng: -58.3 },
    });

    expect(last().url).toBe(
      `${BASE}/api/v1/community/reports?kind=lost&limit=200` +
        '&min_lat=-34.7&max_lat=-34.5&min_lng=-58.6&max_lng=-58.3',
    );
  });

  it('community reports: status and a circle', async () => {
    const { api, last } = setup();

    await api.listCommunityReports({
      status: 'reunited',
      area: { lat: -34.6, lng: -58.4, radius_m: 5000 },
    });

    expect(last().url).toBe(
      `${BASE}/api/v1/community/reports?status=reunited` +
        '&lat=-34.6&lng=-58.4&radius_m=5000',
    );
  });
});

describe('payload shapes', () => {
  it('createZone sends a circle exactly as the backend expects', async () => {
    const created: CircleSafeZone = {
      id: ZONE,
      device_id: DEVICE,
      name: 'Home',
      shape: 'circle',
      center_lat: -34.6037,
      center_lng: -58.3816,
      radius_m: 150,
      active: true,
      created_at: '2026-12-22T10:00:00Z',
    };
    const { api, last } = setup(reply(201, created));

    const zone = await api.createZone(DEVICE, {
      name: 'Home',
      shape: 'circle',
      center_lat: -34.6037,
      center_lng: -58.3816,
      radius_m: 150,
    });

    expect(last().method).toBe('POST');
    expect(last().url).toBe(`${BASE}/api/v1/devices/${DEVICE}/safe-zones`);
    expect(last().body).toBe(
      '{"name":"Home","shape":"circle","center_lat":-34.6037,"center_lng":-58.3816,"radius_m":150}',
    );
    expect(zone).toEqual(created);
    if (zone.shape === 'circle') {
      expect(zone.radius_m).toBe(150);
    }
  });

  it('createZone sends a polygon ring as {lat, lng} vertices', async () => {
    const { api, last } = setup(reply(201, {}));
    const ring = [
      { lat: 0, lng: 0 },
      { lat: 0, lng: 0.001 },
      { lat: 0.001, lng: 0.001 },
      { lat: 0, lng: 0 },
    ];

    await api.createZone(DEVICE, {
      name: 'Park',
      shape: 'polygon',
      vertices: ring,
    });

    expect(last().json).toEqual({
      name: 'Park',
      shape: 'polygon',
      vertices: ring,
    });
  });

  it('createMobileToken sends platform, token, provider and label', async () => {
    const stored: MobilePushToken = {
      id: TOKEN_ID,
      platform: 'ios',
      provider: 'expo',
      token: 'ExponentPushToken[abc123]',
      device_label: "Ana's iPhone",
      created_at: '2026-12-22T10:00:00Z',
      updated_at: '2026-12-22T10:00:00Z',
    };
    const { api, last } = setup(reply(201, stored));

    const token = await api.createMobileToken({
      platform: 'ios',
      token: 'ExponentPushToken[abc123]',
      provider: 'expo',
      device_label: "Ana's iPhone",
    });

    expect(last().method).toBe('POST');
    expect(last().url).toBe(`${BASE}/api/v1/push/mobile-tokens`);
    expect(last().json).toEqual({
      platform: 'ios',
      token: 'ExponentPushToken[abc123]',
      provider: 'expo',
      device_label: "Ana's iPhone",
    });
    expect(token).toEqual(stored);
  });

  it('createDevice returns the one-time collar token', async () => {
    const { api } = setup(
      reply(201, { device_token: 'ptk_secret', id: DEVICE }),
    );

    const device = await api.createDevice({
      name: 'Luna',
      hardware_id: 'HW-1',
    });

    expect(device.device_token).toBe('ptk_secret');
  });
});

describe('responses', () => {
  it('health resolves both the ok (200) and degraded (503) bodies', async () => {
    const ok: HealthStatus = { status: 'ok', database: 'connected' };
    const degraded: HealthStatus = {
      status: 'degraded',
      database: 'disconnected',
    };
    const { api } = setup(reply(200, ok), reply(503, degraded));

    await expect(api.health()).resolves.toEqual(ok);
    await expect(api.health()).resolves.toEqual(degraded);
  });

  it('ringDevice resolves the queued request, and rejects with the wait on 429', async () => {
    const requestedAt = '2026-12-23T10:00:00Z';
    const queued: RingResponse = {
      device: petDevice(DEVICE, 'Luna', { ring_requested_at: requestedAt }),
      ring_requested_at: requestedAt,
      delivery: 'queued',
      cooldown_seconds: 15,
    };
    const message = 'Collar was rung recently; wait 9s before ringing again';
    const { api } = setup(
      reply(202, queued),
      reply(429, { error: message }, { 'retry-after': '9' }),
    );

    await expect(api.ringDevice(DEVICE)).resolves.toEqual(queued);
    await expect(api.ringDevice(DEVICE)).rejects.toMatchObject({
      kind: 'http',
      status: 429,
      message,
      retryAfterSeconds: 9,
    });
  });

  it('204 endpoints resolve to undefined', async () => {
    const { api } = setup(reply(204), reply(204), reply(204), reply(204));

    await expect(api.logout()).resolves.toBeUndefined();
    await expect(api.deleteDevice(DEVICE)).resolves.toBeUndefined();
    await expect(api.deleteZone(DEVICE, ZONE)).resolves.toBeUndefined();
    await expect(api.deleteMobileToken(TOKEN_ID)).resolves.toBeUndefined();
  });

  it('exchangeMobileOAuthCode resolves the session, rejects a used code with 401', async () => {
    const session: SessionResponse = {
      owner: {
        id: '5c1d7a7e-2b9f-4d55-9f43-0f8c2a6d9e11',
        email: 'ana@example.com',
        display_name: 'Ana',
        community_handle: null,
        role: 'owner',
        created_at: '2026-12-22T10:00:00.000Z',
      },
      session_token: `pts_${'0'.repeat(64)}`,
    };
    const { api, last } = setup(
      reply(200, session),
      reply(401, { error: 'Invalid or expired sign-in code' }),
    );

    const payload = { code: MOBILE_CODE, code_verifier: CODE_VERIFIER };
    await expect(api.exchangeMobileOAuthCode(payload)).resolves.toEqual(
      session,
    );
    // Sent without a session: the app is signed out while it exchanges.
    expect(last().headers).not.toHaveProperty('Authorization');
    await expect(api.exchangeMobileOAuthCode(payload)).rejects.toMatchObject({
      kind: 'http',
      status: 401,
      message: 'Invalid or expired sign-in code',
    });
  });

  it('latestTelemetry rejects with the backend 404 message when there is no fix', async () => {
    const { api } = setup(
      reply(404, { error: 'No telemetry found for device' }),
    );

    await expect(api.latestTelemetry(DEVICE)).rejects.toMatchObject({
      status: 404,
      message: 'No telemetry found for device',
    });
  });
});
