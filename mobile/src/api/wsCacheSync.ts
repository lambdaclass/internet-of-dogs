/**
 * Applies live updates (`WsEvent`) to the TanStack Query cache, so screens
 * that read the cache update without refetching:
 *
 * | Event | Cache |
 * | --- | --- |
 * | `connected` | every device, device and community query is invalidated: events may have been missed while disconnected |
 * | `device_created` / `device_updated` | upserted into the device list (newest first) and the device |
 * | `device_deleted` | removed from the list; the device's queries are dropped |
 * | `config_updated` | the device's config, and `config` inside the list and the device, unless the cache is newer (`config_version`) |
 * | `safe_zone_created` / `_updated` / `_deleted` | the device's zone list (oldest first) |
 * | `telemetry` | the device's latest fix (unless the cache has a newer one); history marked stale; triggered alerts added; a battery alert refetches the device list (`battery_tier`) |
 * | `alert_acknowledged` | the alert in the device's alert lists |
 * | `community_pet_updated` / `_removed` | the pet in the community lists (a pet not listed yet only marks them stale) |
 * | `pong` | nothing |
 *
 * Only caches that exist are changed: an event about data no screen has
 * loaded yet does not create a partial cache entry (except the latest fix
 * and the device, which are complete in the event).
 */

import type { QueryClient } from '@tanstack/react-query';

import type {
  Alert,
  AlertsResponse,
  CommunityPetsResponse,
  Device,
  DeviceConfig,
  DevicesResponse,
  SafeZone,
  SafeZonesResponse,
  TelemetryPoint,
  Uuid,
} from '../domain/types';
import { queryKeys } from './queryKeys';
import type { WsEvent } from './ws';

const BATTERY_ALERTS: ReadonlySet<Alert['alert_type']> = new Set([
  'low_battery',
  'critical_battery',
]);

function upsertById<T extends { id: Uuid }>(
  items: readonly T[],
  item: T,
  position: 'start' | 'end',
): T[] {
  const index = items.findIndex(existing => existing.id === item.id);
  if (index !== -1) {
    const next = [...items];
    next[index] = item;
    return next;
  }
  return position === 'start' ? [item, ...items] : [...items, item];
}

function isNewerConfig(
  incoming: DeviceConfig,
  cached: DeviceConfig | undefined,
): boolean {
  return (
    cached === undefined || incoming.config_version >= cached.config_version
  );
}

function setDevice(queryClient: QueryClient, device: Device): void {
  queryClient.setQueryData<DevicesResponse>(queryKeys.devices, data =>
    data === undefined
      ? data
      : { ...data, devices: upsertById(data.devices, device, 'start') },
  );
  queryClient.setQueryData<Device>(queryKeys.device(device.id), device);
}

function removeDevice(queryClient: QueryClient, deviceId: Uuid): void {
  queryClient.setQueryData<DevicesResponse>(queryKeys.devices, data =>
    data === undefined
      ? data
      : {
          ...data,
          devices: data.devices.filter(device => device.id !== deviceId),
        },
  );
  queryClient.removeQueries({ queryKey: queryKeys.deviceScope(deviceId) });
}

function setConfig(queryClient: QueryClient, config: DeviceConfig): void {
  const deviceId = config.device_id;
  queryClient.setQueryData<DeviceConfig>(
    queryKeys.deviceConfig(deviceId),
    cached => (isNewerConfig(config, cached) ? config : cached),
  );
  const withConfig = (device: Device): Device =>
    device.id === deviceId && isNewerConfig(config, device.config)
      ? { ...device, config }
      : device;
  queryClient.setQueryData<DevicesResponse>(queryKeys.devices, data =>
    data === undefined
      ? data
      : { ...data, devices: data.devices.map(withConfig) },
  );
  queryClient.setQueryData<Device>(queryKeys.device(deviceId), device =>
    device === undefined ? device : withConfig(device),
  );
}

function updateZones(
  queryClient: QueryClient,
  deviceId: Uuid,
  update: (zones: SafeZone[]) => SafeZone[],
): void {
  queryClient.setQueryData<SafeZonesResponse>(
    queryKeys.safeZones(deviceId),
    data =>
      data === undefined
        ? data
        : { ...data, safe_zones: update(data.safe_zones) },
  );
}

function updateAlerts(
  queryClient: QueryClient,
  deviceId: Uuid,
  update: (alerts: Alert[]) => Alert[],
): void {
  queryClient.setQueriesData<AlertsResponse>(
    { queryKey: queryKeys.alertsScope(deviceId) },
    data =>
      data === undefined ? data : { ...data, alerts: update(data.alerts) },
  );
}

/** Newest first, like `GET .../alerts` (`recorded_at DESC, created_at DESC`). */
function byRecency(a: Alert, b: Alert): number {
  return (
    Date.parse(b.recorded_at) - Date.parse(a.recorded_at) ||
    Date.parse(b.created_at) - Date.parse(a.created_at)
  );
}

function addAlerts(alerts: Alert[], added: readonly Alert[]): Alert[] {
  let next = alerts;
  for (const alert of added) {
    next = upsertById(next, alert, 'start');
  }
  return [...next].sort(byRecency);
}

function setLatest(queryClient: QueryClient, point: TelemetryPoint): void {
  queryClient.setQueryData<TelemetryPoint | null>(
    queryKeys.latestTelemetry(point.device_id),
    cached =>
      cached === undefined ||
      cached === null ||
      Date.parse(point.recorded_at) >= Date.parse(cached.recorded_at)
        ? point
        : cached,
  );
}

function updateCommunity(
  queryClient: QueryClient,
  update: (data: CommunityPetsResponse) => CommunityPetsResponse,
): void {
  queryClient.setQueriesData<CommunityPetsResponse>(
    { queryKey: queryKeys.community },
    data => (data === undefined ? data : update(data)),
  );
}

/** Apply one live event to the cache. */
export function applyWsEvent(queryClient: QueryClient, event: WsEvent): void {
  switch (event.type) {
    case 'connected':
      // Whatever happened while disconnected was not delivered: refetch
      // what is on screen, mark the rest stale.
      queryClient.invalidateQueries({ queryKey: queryKeys.devices });
      queryClient.invalidateQueries({ queryKey: queryKeys.community });
      return;
    case 'pong':
      return;
    case 'device_created':
    case 'device_updated':
      setDevice(queryClient, event.device);
      return;
    case 'device_deleted':
      removeDevice(queryClient, event.device_id);
      return;
    case 'config_updated':
      setConfig(queryClient, event.config);
      return;
    case 'safe_zone_created':
    case 'safe_zone_updated':
      updateZones(queryClient, event.safe_zone.device_id, zones =>
        upsertById(zones, event.safe_zone, 'end'),
      );
      return;
    case 'safe_zone_deleted':
      updateZones(queryClient, event.device_id, zones =>
        zones.filter(zone => zone.id !== event.safe_zone_id),
      );
      return;
    case 'telemetry': {
      const deviceId = event.telemetry.device_id;
      setLatest(queryClient, event.telemetry);
      // A history range may now include this point: refetch it next time it
      // is shown (not now: in live mode points arrive every few seconds).
      queryClient.invalidateQueries({
        queryKey: queryKeys.historyScope(deviceId),
        refetchType: 'none',
      });
      if (event.alerts_triggered.length > 0) {
        updateAlerts(queryClient, deviceId, alerts =>
          addAlerts(alerts, event.alerts_triggered),
        );
      }
      if (
        event.alerts_triggered.some(alert =>
          BATTERY_ALERTS.has(alert.alert_type),
        )
      ) {
        // The device's battery_tier changed with it.
        queryClient.invalidateQueries({
          queryKey: queryKeys.devices,
          exact: true,
        });
        queryClient.invalidateQueries({
          queryKey: queryKeys.device(deviceId),
        });
      }
      return;
    }
    case 'alert_acknowledged':
      updateAlerts(queryClient, event.device_id, alerts =>
        alerts.map(alert =>
          alert.id === event.alert.id ? event.alert : alert,
        ),
      );
      return;
    case 'community_pet_updated': {
      let listed = false;
      updateCommunity(queryClient, data => {
        const index = data.pets.findIndex(
          pet => pet.pet_id === event.pet.pet_id,
        );
        if (index === -1) {
          return data;
        }
        listed = true;
        const pets = [...data.pets];
        pets[index] = event.pet;
        return { ...data, pets };
      });
      if (!listed) {
        // Whether a new pet belongs in a list depends on its area and
        // filters: let the next fetch decide.
        queryClient.invalidateQueries({
          queryKey: queryKeys.community,
          refetchType: 'none',
        });
      }
      return;
    }
    case 'community_pet_removed':
      updateCommunity(queryClient, data => ({
        ...data,
        pets: data.pets.filter(pet => pet.pet_id !== event.pet_id),
      }));
      return;
  }
}

/** Apply every event of `socket` to `queryClient`; returns the unsubscribe function. */
export function syncQueryCache(
  socket: { subscribe(listener: (event: WsEvent) => void): () => void },
  queryClient: QueryClient,
): () => void {
  return socket.subscribe(event => applyWsEvent(queryClient, event));
}
