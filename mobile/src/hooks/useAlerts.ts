/** The alerts of every pet of the owner, kept current by the WebSocket. */

import { useQueries, type UseQueryResult } from '@tanstack/react-query';

import { alertsQuery } from '../api/queries';
import { compareAlerts } from '../domain/alerts';
import type { Alert, AlertsResponse } from '../domain/types';
import { useServices } from '../services';
import { useDevices } from './useDevices';

export interface AlertsInbox {
  /** Of every pet, newest first. */
  alerts: Alert[];
  unacknowledged: number;
  /** Some pet's alerts have not loaded yet. */
  isPending: boolean;
  /** Why some pet's alerts could not be loaded, if any. */
  error: Error | null;
}

// Outside the hook: a stable function lets TanStack Query reuse the result.
const combineAlerts = (
  results: UseQueryResult<AlertsResponse>[],
): AlertsInbox => {
  const alerts = results
    .flatMap(({ data }) => data?.alerts ?? [])
    .sort(compareAlerts);
  return {
    alerts,
    unacknowledged: alerts.filter(alert => alert.acknowledged_at === null)
      .length,
    isPending: results.some(result => result.isPending),
    error: results.find(result => result.isError)?.error ?? null,
  };
};

export function useAlerts(): AlertsInbox {
  const { api } = useServices();
  const devices = useDevices().data?.devices ?? [];
  return useQueries({
    queries: devices.map(device => alertsQuery(api, device.id)),
    combine: combineAlerts,
  });
}
