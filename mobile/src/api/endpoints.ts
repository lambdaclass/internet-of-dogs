/**
 * Typed `/health` and `/api/v1/*` endpoints for owner sessions
 * (`backend/lib/internet_of_dogs_web/router.ex`). Every method resolves with
 * the response body exactly as the backend sends it (see
 * `../domain/types.ts`) and rejects with `ApiError`. Path parameters are
 * URL-encoded.
 *
 * Not covered on purpose: the collar uploads (`/api/v1/telemetry*`, collar
 * tokens only), the browser OAuth redirects (`/api/v1/auth/oauth/:provider/start`
 * and the callbacks, which run in the system browser: see `./oauth.ts`),
 * Web Push, webhooks and deliveries (web dashboard), and `/api/v1/admin/*`.
 */

import {
  apiClient,
  type ApiClient,
  type Query,
  type RequestOptions,
} from './client';
import type {
  Alert,
  AlertsQuery,
  AlertsResponse,
  AuthProviders,
  CommunityPetsQuery,
  CommunityPetsResponse,
  CommunityReportCreatedResponse,
  CommunityReportCreatePayload,
  CommunityReportFlagResponse,
  CommunityReportPatch,
  CommunityReportResponse,
  CommunityReportsQuery,
  CommunityReportsResponse,
  CommunityReportUpdatePayload,
  CommunityReportUpdateResponse,
  DemoAccountsResponse,
  DemoLoginPayload,
  DevSessionPayload,
  Device,
  DeviceConfig,
  DeviceConfigPatch,
  DeviceCreatePayload,
  DevicesResponse,
  DeviceWithToken,
  FavoritePatch,
  HealthStatus,
  HistoryQuery,
  HistoryResponse,
  LatestTelemetryResponse,
  LostReportPayload,
  MeResponse,
  MobileExchangePayload,
  MobilePushToken,
  MobilePushTokenPayload,
  MobilePushTokensResponse,
  ProfilePatch,
  RingResponse,
  RotateTokenResponse,
  SafeZone,
  SafeZoneCreatePayload,
  SafeZonePatchPayload,
  SafeZonesResponse,
  SessionResponse,
  SharingPatch,
  Uuid,
} from '../domain/types';

const segment = encodeURIComponent;

const devicePath = (deviceId: Uuid) => `/api/v1/devices/${segment(deviceId)}`;

const timestamp = (value: string | Date | undefined) =>
  value instanceof Date ? value.toISOString() : value;

function historyQuery(query: HistoryQuery): Query {
  return {
    from: timestamp(query.from),
    to: timestamp(query.to),
    limit: query.limit,
  };
}

function communityQuery(query: CommunityPetsQuery): Query {
  const { area } = query;
  const base = { lost_only: query.lost_only, limit: query.limit };
  if (area === undefined) {
    return base;
  }
  if ('radius_m' in area) {
    return { ...base, lat: area.lat, lng: area.lng, radius_m: area.radius_m };
  }
  return {
    ...base,
    min_lat: area.min_lat,
    max_lat: area.max_lat,
    min_lng: area.min_lng,
    max_lng: area.max_lng,
  };
}

/** Up to 8 MB of photos: `DEFAULT_TIMEOUT_MS` is too short for a slow network. */
export const PHOTO_UPLOAD_TIMEOUT_MS = 120_000;

/** Up to 5000 fixes, over 1 MB: likewise. */
export const HISTORY_TIMEOUT_MS = 30_000;

const communityReportPath = (reportId: Uuid) =>
  `/api/v1/community/reports/${segment(reportId)}`;

const communityReportsQuery = ({
  kind,
  status,
  limit,
  area,
}: CommunityReportsQuery): Query => ({ kind, status, limit, ...area });

export function createApi(client: ApiClient) {
  const { request } = client;

  return {
    // Health -----------------------------------------------------------------

    /** `GET /health`. A `503` resolves with the `degraded` body instead of rejecting. */
    health: (options: Pick<RequestOptions, 'timeoutMs'> = {}) =>
      request<HealthStatus>('GET', '/health', undefined, {
        acceptStatus: [503],
        ...options,
      }),

    // Authentication -------------------------------------------------------

    /** `GET /api/v1/auth/providers` (public). */
    providers: () => request<AuthProviders>('GET', '/api/v1/auth/providers'),

    /** `GET /api/v1/auth/me`. */
    me: () => request<MeResponse>('GET', '/api/v1/auth/me'),

    /** `PATCH /api/v1/auth/me`: set or clear (`null`) the community handle. */
    patchMe: (patch: ProfilePatch) =>
      request<MeResponse>('PATCH', '/api/v1/auth/me', patch),

    /** `POST /api/v1/auth/logout` (`204`): ends this session only. */
    logout: () => request<void>('POST', '/api/v1/auth/logout'),

    /** `GET /api/v1/auth/demo-accounts` (`404` unless `DEMO_MODE`). */
    demoAccounts: () =>
      request<DemoAccountsResponse>('GET', '/api/v1/auth/demo-accounts'),

    /** `POST /api/v1/auth/demo-login` (`DEMO_MODE`, `@demo.local` accounts only). */
    demoLogin: (payload: DemoLoginPayload) =>
      request<SessionResponse>('POST', '/api/v1/auth/demo-login', payload),

    /** `POST /api/v1/auth/dev-session` (`DEV_AUTH_ENABLED`, never in production). */
    devSession: (payload: DevSessionPayload) =>
      request<SessionResponse>('POST', '/api/v1/auth/dev-session', payload),

    /**
     * `POST /api/v1/auth/oauth/mobile-exchange`: trade the single-use code of
     * a Google or Apple sign-in (`return_to=mobile`), with the PKCE verifier
     * the sign-in was started with, for a session. `401` when the code is
     * invalid, used or expired, or the verifier is not its own.
     */
    exchangeMobileOAuthCode: (payload: MobileExchangePayload) =>
      request<SessionResponse>(
        'POST',
        '/api/v1/auth/oauth/mobile-exchange',
        payload,
      ),

    // Devices --------------------------------------------------------------

    /** `GET /api/v1/devices`. */
    listDevices: () => request<DevicesResponse>('GET', '/api/v1/devices'),

    /** `GET /api/v1/devices/:id`. */
    getDevice: (deviceId: Uuid) => request<Device>('GET', devicePath(deviceId)),

    /** `POST /api/v1/devices` (`201`): the only response with the collar token. */
    createDevice: (payload: DeviceCreatePayload) =>
      request<DeviceWithToken>('POST', '/api/v1/devices', payload),

    /** `DELETE /api/v1/devices/:id` (`204`). */
    deleteDevice: (deviceId: Uuid) =>
      request<void>('DELETE', devicePath(deviceId)),

    /** `POST /api/v1/devices/:id/rotate-token`: the old token stops working. */
    rotateDeviceToken: (deviceId: Uuid) =>
      request<RotateTokenResponse>(
        'POST',
        `${devicePath(deviceId)}/rotate-token`,
      ),

    /** `GET /api/v1/devices/:id/config`. */
    getDeviceConfig: (deviceId: Uuid) =>
      request<DeviceConfig>('GET', `${devicePath(deviceId)}/config`),

    /** `PATCH /api/v1/devices/:id/config`: answers the new config (bumped `config_version`). */
    patchDeviceConfig: (deviceId: Uuid, patch: DeviceConfigPatch) =>
      request<DeviceConfig>('PATCH', `${devicePath(deviceId)}/config`, patch),

    /** `PATCH /api/v1/devices/:id/sharing`: answers the updated device. */
    patchSharing: (deviceId: Uuid, patch: SharingPatch) =>
      request<Device>('PATCH', `${devicePath(deviceId)}/sharing`, patch),

    /**
     * `POST /api/v1/devices/:id/lost`: report the pet lost (or renew the
     * report). Without a payload no body is sent and the TTL is 24 h.
     */
    markLost: (deviceId: Uuid, payload?: LostReportPayload) =>
      request<Device>('POST', `${devicePath(deviceId)}/lost`, payload),

    /** `DELETE /api/v1/devices/:id/lost`: the pet was found. Answers the device. */
    clearLost: (deviceId: Uuid) =>
      request<Device>('DELETE', `${devicePath(deviceId)}/lost`),

    /** `PATCH /api/v1/devices/:id/favorite`: answers the updated device. */
    patchFavorite: (deviceId: Uuid, patch: FavoritePatch) =>
      request<Device>('PATCH', `${devicePath(deviceId)}/favorite`, patch),

    /**
     * `POST /api/v1/devices/:id/ring` (`202`): ask the collar to ring. The
     * server only records the request. Rejects with a `429` `ApiError` (see
     * `retryAfterSeconds`) while the previous request cools down.
     */
    ringDevice: (deviceId: Uuid) =>
      request<RingResponse>('POST', `${devicePath(deviceId)}/ring`),

    // Telemetry ------------------------------------------------------------

    /** `GET /api/v1/devices/:id/latest` (`404` when the device has no fix yet). */
    latestTelemetry: (deviceId: Uuid) =>
      request<LatestTelemetryResponse>('GET', `${devicePath(deviceId)}/latest`),

    /** `GET /api/v1/devices/:id/history?from=&to=&limit=`. */
    history: (deviceId: Uuid, query: HistoryQuery = {}) =>
      request<HistoryResponse>(
        'GET',
        `${devicePath(deviceId)}/history`,
        undefined,
        { query: historyQuery(query), timeoutMs: HISTORY_TIMEOUT_MS },
      ),

    // Safe zones -----------------------------------------------------------

    /** `GET /api/v1/devices/:id/safe-zones`. */
    listZones: (deviceId: Uuid) =>
      request<SafeZonesResponse>('GET', `${devicePath(deviceId)}/safe-zones`),

    /** `POST /api/v1/devices/:id/safe-zones` (`201`). */
    createZone: (deviceId: Uuid, payload: SafeZoneCreatePayload) =>
      request<SafeZone>('POST', `${devicePath(deviceId)}/safe-zones`, payload),

    /** `PATCH /api/v1/devices/:id/safe-zones/:zone_id`. */
    patchZone: (deviceId: Uuid, zoneId: Uuid, patch: SafeZonePatchPayload) =>
      request<SafeZone>(
        'PATCH',
        `${devicePath(deviceId)}/safe-zones/${segment(zoneId)}`,
        patch,
      ),

    /** `DELETE /api/v1/devices/:id/safe-zones/:zone_id` (`204`). */
    deleteZone: (deviceId: Uuid, zoneId: Uuid) =>
      request<void>(
        'DELETE',
        `${devicePath(deviceId)}/safe-zones/${segment(zoneId)}`,
      ),

    // Alerts ---------------------------------------------------------------

    /** `GET /api/v1/devices/:id/alerts?limit=`, newest first. */
    listAlerts: (deviceId: Uuid, query: AlertsQuery = {}) =>
      request<AlertsResponse>(
        'GET',
        `${devicePath(deviceId)}/alerts`,
        undefined,
        {
          query: { limit: query.limit },
        },
      ),

    /** `POST /api/v1/devices/:id/alerts/:alert_id/ack`: idempotent. */
    ackAlert: (deviceId: Uuid, alertId: Uuid) =>
      request<Alert>(
        'POST',
        `${devicePath(deviceId)}/alerts/${segment(alertId)}/ack`,
      ),

    // Community map --------------------------------------------------------

    /** `GET /api/v1/community/pets` with an optional bounding box or circle. */
    communityPets: (query: CommunityPetsQuery = {}) =>
      request<CommunityPetsResponse>(
        'GET',
        '/api/v1/community/pets',
        undefined,
        {
          query: communityQuery(query),
        },
      ),

    /**
     * `GET /api/v1/community/reports`: active reports, optionally of one kind
     * or area, without contact details.
     */
    listCommunityReports: (query: CommunityReportsQuery = {}) =>
      request<CommunityReportsResponse>(
        'GET',
        '/api/v1/community/reports',
        undefined,
        { query: communityReportsQuery(query) },
      ),

    /**
     * `GET /api/v1/community/reports/:id`: one report with its contact details
     * and updates, and whether the caller manages it.
     */
    getCommunityReport: (reportId: Uuid) =>
      request<CommunityReportResponse>('GET', communityReportPath(reportId)),

    /**
     * `POST /api/v1/community/reports` (`201`): a dog somebody lost or found,
     * with up to three photos. Rejects with a `429` `ApiError` after too many
     * in an hour.
     */
    createCommunityReport: (payload: CommunityReportCreatePayload) =>
      request<CommunityReportCreatedResponse>(
        'POST',
        '/api/v1/community/reports',
        payload,
        payload.photos?.length ? { timeoutMs: PHOTO_UPLOAD_TIMEOUT_MS } : {},
      ),

    /**
     * `PATCH /api/v1/community/reports/:id`: change the fields in `patch`,
     * which also keeps the report on the map for another 30 days, and brings
     * back one that had expired. `403` unless the caller manages the report,
     * `409` once the dog is back home.
     */
    updateCommunityReport: (reportId: Uuid, patch: CommunityReportPatch) =>
      request<CommunityReportResponse>(
        'PATCH',
        communityReportPath(reportId),
        patch,
      ),

    /**
     * `POST /api/v1/community/reports/:id/resolve`: the dog is back home.
     * Idempotent. `403` unless the caller manages the report.
     */
    resolveCommunityReport: (reportId: Uuid) =>
      request<CommunityReportResponse>(
        'POST',
        `${communityReportPath(reportId)}/resolve`,
      ),

    /**
     * `POST /api/v1/community/reports/:id/updates` (`201`): a comment, or
     * where and when somebody saw the dog. Everyone can read it. `409` once
     * the report is not active, `429` after too many in an hour.
     */
    addCommunityReportUpdate: (
      reportId: Uuid,
      payload: CommunityReportUpdatePayload,
    ) =>
      request<CommunityReportUpdateResponse>(
        'POST',
        `${communityReportPath(reportId)}/updates`,
        payload,
      ),

    /**
     * `POST /api/v1/community/reports/:id/flag`: ask the platform admins to
     * look at a report. It takes no reason. Flagging it again also succeeds,
     * without counting. `404` once the report is not active, `429` after too
     * many in an hour.
     */
    flagCommunityReport: (reportId: Uuid) =>
      request<CommunityReportFlagResponse>(
        'POST',
        `${communityReportPath(reportId)}/flag`,
      ),

    // Native push ----------------------------------------------------------

    /** `GET /api/v1/push/mobile-tokens`. */
    listMobileTokens: () =>
      request<MobilePushTokensResponse>('GET', '/api/v1/push/mobile-tokens'),

    /** `POST /api/v1/push/mobile-tokens` (`201`): register or update this install's token. */
    createMobileToken: (payload: MobilePushTokenPayload) =>
      request<MobilePushToken>('POST', '/api/v1/push/mobile-tokens', payload),

    /** `DELETE /api/v1/push/mobile-tokens/:id` (`204`): call on sign-out. */
    deleteMobileToken: (
      tokenId: Uuid,
      options?: Pick<RequestOptions, 'timeoutMs'>,
    ) =>
      request<void>(
        'DELETE',
        `/api/v1/push/mobile-tokens/${segment(tokenId)}`,
        undefined,
        options,
      ),
  };
}

export type Api = ReturnType<typeof createApi>;

/** The app-wide API, on the shared `apiClient`. */
export const api: Api = createApi(apiClient);
