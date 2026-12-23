/**
 * TanStack Query keys of the API data the app caches. Per-device data nests
 * under `['devices', id]`, so a whole device can be invalidated or removed
 * with one prefix. The cached value of each key is noted next to it.
 */

import type {
  CommunityFilter,
  CommunityReportsFilter,
} from '../domain/community';
import type { HistoryQuery, Uuid } from '../domain/types';

export const queryKeys = {
  /** `AuthProviders` (`GET /api/v1/auth/providers`). */
  providers: ['auth', 'providers'] as const,
  /** `DemoAccountsResponse` (`GET /api/v1/auth/demo-accounts`). */
  demoAccounts: ['auth', 'demo-accounts'] as const,
  /** `DevicesResponse` (`GET /api/v1/devices`): favorites first, then newest first. */
  devices: ['devices'] as const,
  /** Every per-device query of one device. */
  deviceScope: (deviceId: Uuid) => ['devices', deviceId] as const,
  /** `Device` (`GET /api/v1/devices/:id`). */
  device: (deviceId: Uuid) => ['devices', deviceId, 'detail'] as const,
  /** `DeviceConfig` (`GET /api/v1/devices/:id/config`). */
  deviceConfig: (deviceId: Uuid) => ['devices', deviceId, 'config'] as const,
  /** `TelemetryPoint | null` (`GET .../latest`; `null` when the device has no fix yet). */
  latestTelemetry: (deviceId: Uuid) => ['devices', deviceId, 'latest'] as const,
  /** Every history query of a device (prefix). */
  historyScope: (deviceId: Uuid) => ['devices', deviceId, 'history'] as const,
  /** `HistoryResponse` (`GET .../history`) of one range. */
  history: (deviceId: Uuid, query: HistoryQuery = {}) =>
    [
      'devices',
      deviceId,
      'history',
      {
        from: timestampKey(query.from),
        to: timestampKey(query.to),
        limit: query.limit ?? null,
      },
    ] as const,
  /** `SafeZonesResponse` (`GET .../safe-zones`), oldest first. */
  safeZones: (deviceId: Uuid) => ['devices', deviceId, 'safe-zones'] as const,
  /** Every alerts query of a device (prefix). */
  alertsScope: (deviceId: Uuid) => ['devices', deviceId, 'alerts'] as const,
  /** `AlertsResponse` (`GET .../alerts?limit=`), newest first. */
  alerts: (deviceId: Uuid, limit?: number) =>
    ['devices', deviceId, 'alerts', { limit: limit ?? null }] as const,
  /** Every community map query (prefix): pets and reports. */
  community: ['community'] as const,
  /** Every query of other owners' pets (prefix). */
  communityPetsScope: ['community', 'pets'] as const,
  /**
   * `CommunityPetsResult` (`GET /api/v1/community/pets` of each area). Live
   * updates read the filter back from the key (`./wsCacheSync.ts`).
   */
  communityPets: (filter: CommunityFilter) =>
    ['community', 'pets', filter] as const,
  /** Every list of community reports (prefix). */
  communityReportsScope: ['community', 'reports'] as const,
  /**
   * `CommunityReportsResult` (`GET /api/v1/community/reports` of each area).
   * Its filter is read back from the key, as for `communityPets`.
   */
  communityReports: (filter: CommunityReportsFilter) =>
    ['community', 'reports', filter] as const,
  /** Every report asked for on its own (prefix). */
  communityReportScope: ['community', 'report'] as const,
  /** `CommunityReportDetail` (`GET /api/v1/community/reports/:id`). */
  communityReport: (reportId: Uuid) =>
    ['community', 'report', reportId] as const,
};

/** Keys of the mutations whose progress more than one component shows. */
export const mutationKeys = {
  favorite: (deviceId: Uuid) => ['favorite', deviceId] as const,
  lost: (deviceId: Uuid) => ['lost', deviceId] as const,
  ring: (deviceId: Uuid) => ['ring', deviceId] as const,
};

function timestampKey(value: string | Date | undefined): string | null {
  if (value === undefined) {
    return null;
  }
  return value instanceof Date ? value.toISOString() : value;
}
