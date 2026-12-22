/** The owner's devices and their latest fixes, kept current by the WebSocket. */

import {
  useQueries,
  useQuery,
  type UseQueryResult,
} from '@tanstack/react-query';

import { devicesQuery, latestTelemetryQuery } from '../api/queries';
import type { Device, TelemetryPoint } from '../domain/types';
import { useServices } from '../services';

export function useDevices() {
  const { api } = useServices();
  return useQuery(devicesQuery(api));
}

export interface LatestFix {
  /** `null`: the collar has not sent a fix yet; `undefined`: not loaded. */
  point: TelemetryPoint | null | undefined;
  failed: boolean;
}

export interface LatestFixes {
  /** In the order of the devices. */
  fixes: LatestFix[];
  /** Every device's fix has loaded (or failed to). */
  settled: boolean;
}

// Outside the hook: a stable function lets TanStack Query reuse the result.
const combineFixes = (
  results: UseQueryResult<TelemetryPoint | null>[],
): LatestFixes => ({
  fixes: results.map(({ data, isError }) => ({
    point: data,
    failed: isError && data === undefined,
  })),
  settled: results.every(result => !result.isPending),
});

export function useLatestFixes(devices: readonly Device[]): LatestFixes {
  const { api } = useServices();
  return useQueries({
    queries: devices.map(device => latestTelemetryQuery(api, device.id)),
    combine: combineFixes,
  });
}
