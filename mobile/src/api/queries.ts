/**
 * TanStack Query definitions shared by more than one component, so they all
 * read (and the WebSocket updates, `./wsCacheSync.ts`) the same cache entry.
 */

import { queryOptions } from '@tanstack/react-query';

import {
  mergeCommunityPets,
  mergeCommunityReports,
  type CommunityFilter,
  type CommunityReportsFilter,
} from '../domain/community';
import {
  ALERTS_LIMIT_DEFAULT,
  COMMUNITY_LIMIT_DEFAULT,
  COMMUNITY_REPORTS_LIMIT_DEFAULT,
  HISTORY_LIMIT_MAX,
} from '../domain/limits';
import type {
  CommunityPetsResponse,
  CommunityReport,
  CommunityReportDetail,
  TelemetryPoint,
  Uuid,
} from '../domain/types';
import { HISTORY_RANGE_MS, type HistoryRange } from '../state/mapStore';
import { ApiError } from './client';
import type { Api } from './endpoints';
import { queryKeys } from './queryKeys';

/**
 * For the queries that are saved on the phone (`../state/queryPersister.ts`):
 * one that left the cache for lack of use would leave the phone too.
 */
const SAVED = { gcTime: Infinity } as const;

export function devicesQuery(api: Api) {
  return queryOptions({
    ...SAVED,
    queryKey: queryKeys.devices,
    queryFn: api.listDevices,
  });
}

/** The latest fix, or `null` when the device has none yet (the API's `404`). */
export function latestTelemetryQuery(api: Api, deviceId: Uuid) {
  return queryOptions({
    ...SAVED,
    queryKey: queryKeys.latestTelemetry(deviceId),
    queryFn: async (): Promise<TelemetryPoint | null> => {
      try {
        return (await api.latestTelemetry(deviceId)).telemetry;
      } catch (error) {
        if (error instanceof ApiError && error.isNotFound) {
          return null;
        }
        throw error;
      }
    },
  });
}

/**
 * Fixes asked for per history range: as many as the API gives. It answers the
 * *oldest* ones of the range first, so a reply this long may be missing the
 * latest part of it, and the playback sheet says so.
 */
export const HISTORY_POINT_LIMIT = HISTORY_LIMIT_MAX;

/** The route of the `range` that ends at `to` (epoch ms). */
export function historyQuery(
  api: Api,
  deviceId: Uuid,
  range: HistoryRange,
  to: number,
) {
  const query = {
    from: new Date(to - HISTORY_RANGE_MS[range]),
    to: new Date(to),
    limit: HISTORY_POINT_LIMIT,
  };
  return queryOptions({
    queryKey: queryKeys.history(deviceId, query),
    queryFn: () => api.history(deviceId, query),
    // The range is fixed in the past: only an event that invalidates it
    // (a fix uploaded late, a reconnection) makes it stale.
    staleTime: Infinity,
  });
}

/** The device's latest alerts (`ALERTS_LIMIT_DEFAULT`), newest first. */
export function alertsQuery(api: Api, deviceId: Uuid) {
  const query = { limit: ALERTS_LIMIT_DEFAULT };
  return queryOptions({
    ...SAVED,
    queryKey: queryKeys.alerts(deviceId, query.limit),
    queryFn: () => api.listAlerts(deviceId, query),
  });
}

export interface CommunityPetsResult extends CommunityPetsResponse {
  /** An area has more pets than one reply carries: only the latest are listed. */
  truncated: boolean;
}

/** Other owners' pets in every area of `filter`, each pet once. */
export function communityPetsQuery(api: Api, filter: CommunityFilter) {
  return queryOptions({
    queryKey: queryKeys.communityPets(filter),
    queryFn: async (): Promise<CommunityPetsResult> => {
      const limit = COMMUNITY_LIMIT_DEFAULT;
      const replies = await Promise.all(
        filter.areas.map(area =>
          api.communityPets({ lost_only: filter.lost_only, limit, area }),
        ),
      );
      return {
        pets: mergeCommunityPets(replies.map(({ pets }) => pets)),
        truncated: replies.some(({ pets }) => pets.length >= limit),
      };
    },
  });
}

export interface CommunityReportsResult {
  reports: CommunityReport[];
  /** As in `CommunityPetsResult`. */
  truncated: boolean;
}

/**
 * The active reports in every area of `filter`, each once. The `lost_pets` of
 * the replies are left out: `communityPetsQuery` has them, with more detail.
 */
export function communityReportsQuery(
  api: Api,
  { kind, areas }: CommunityReportsFilter,
) {
  return queryOptions({
    queryKey: queryKeys.communityReports({ kind, areas }),
    queryFn: async (): Promise<CommunityReportsResult> => {
      const limit = COMMUNITY_REPORTS_LIMIT_DEFAULT;
      const replies = await Promise.all(
        areas.map(area =>
          api.listCommunityReports({ kind: kind ?? undefined, limit, area }),
        ),
      );
      return {
        reports: mergeCommunityReports(replies.map(({ reports }) => reports)),
        truncated: replies.some(({ reports }) => reports.length >= limit),
      };
    },
  });
}

/** One report, with what the lists leave out: contact details and updates. */
export function communityReportQuery(api: Api, reportId: Uuid) {
  return queryOptions({
    queryKey: queryKeys.communityReport(reportId),
    queryFn: async (): Promise<CommunityReportDetail> =>
      (await api.getCommunityReport(reportId)).report,
  });
}
