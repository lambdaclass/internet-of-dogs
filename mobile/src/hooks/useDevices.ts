/** The owner's devices and their latest fixes, kept current by the WebSocket. */

import {
  useQueries,
  useQuery,
  type UseQueryResult,
} from '@tanstack/react-query';

import { devicesQuery, latestTelemetryQuery } from '../api/queries';
import { byNewest } from '../domain/pets';
import type { Device, DevicesResponse, TelemetryPoint } from '../domain/types';
import { useServices } from '../services';

// Outside the hook: a stable function lets TanStack Query reuse the result.
const newestFirst = (data: DevicesResponse): DevicesResponse => ({
  ...data,
  devices: [...data.devices].sort(byNewest),
});

/** Newest first: the API's order would move a pet when it becomes a favorite. */
export function useDevices() {
  const { api } = useServices();
  return useQuery({ ...devicesQuery(api), select: newestFirst });
}

export interface LatestFix {
  /** `null`: the collar has not sent a fix yet; `undefined`: not loaded. */
  point: TelemetryPoint | null | undefined;
  failed: boolean;
}

export interface LatestFixes {
  /** In the order of the devices. */
  fixes: LatestFix[];
  /** Every device's fix has loaded, or failed to, or waits for a connection. */
  settled: boolean;
}

// Outside the hook, like `newestFirst`.
const combineFixes = (
  results: UseQueryResult<TelemetryPoint | null>[],
): LatestFixes => ({
  fixes: results.map(({ data, isError, isPaused }) => ({
    point: data,
    failed: (isError || isPaused) && data === undefined,
  })),
  settled: results.every(({ isPending, isPaused }) => !isPending || isPaused),
});

export function useLatestFixes(devices: readonly Device[]): LatestFixes {
  const { api } = useServices();
  return useQueries({
    queries: devices.map(device => latestTelemetryQuery(api, device.id)),
    combine: combineFixes,
  });
}
