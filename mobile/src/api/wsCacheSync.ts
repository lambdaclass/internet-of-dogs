/**
 * Applies live updates (`WsEvent`) to the TanStack Query cache, so screens
 * that read the cache update without refetching:
 *
 * | Event | Cache |
 * | --- | --- |
 * | `connected` | every device, device and community query is invalidated: events may have been missed while disconnected |
 * | `device_created` / `device_updated` | upserted into the device list (newest first) and the device, keeping a newer `config` |
 * | `device_deleted` | removed from the list; the device's queries are dropped |
 * | `config_updated` | the device's config, and `config` inside the list and the device, unless the cache is newer (`config_version`) |
 * | `safe_zone_created` / `_updated` / `_deleted` | the device's zone list (oldest first) |
 * | `telemetry` | the device's latest fix (unless the cache has a newer one); history marked stale; triggered alerts added; a battery alert refetches the device list (`battery_tier`) |
 * | `alert_acknowledged` | the alert in the device's alert lists |
 * | `community_pet_updated` / `_removed` | the pet in each list of community pets: added, updated or removed, as the list's areas and filter say |
 * | `community_report_created` / `_updated` | the same, for each list of reports; the report on its own is asked for again (the event has no contact details) |
 * | `community_report_resolved` | the report leaves every list |
 * | `community_report_update_added` | `update_count` in the lists; the report on its own is asked for again |
 * | `pong` | nothing |
 *
 * Only caches that exist are changed: an event about data no screen has
 * loaded yet does not create a partial cache entry (except the latest fix
 * and the device, which are complete in the event).
 *
 * The report events come from a feed of their own (`syncReportsCache`), whose
 * `connected` says nothing about the other data.
 */

import type { QueryClient } from '@tanstack/react-query';

import { compareAlerts } from '../domain/alerts';
import {
  matchesCommunityFilter,
  matchesReportsFilter,
  type CommunityFilter,
  type CommunityReportsFilter,
} from '../domain/community';
import type {
  Alert,
  AlertsResponse,
  CommunityPet,
  CommunityPetsResponse,
  CommunityReport,
  Device,
  DeviceConfig,
  DevicesResponse,
  SafeZone,
  SafeZonesResponse,
  TelemetryPoint,
  Uuid,
} from '../domain/types';
import type { CommunityReportsResult } from './queries';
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

/**
 * Replace the device, but keep a newer config: the reply to one request (a
 * lost report) may arrive after the reply to a later one (another mode).
 */
function setDevice(queryClient: QueryClient, device: Device): void {
  const merge = (cached: Device | undefined): Device =>
    cached === undefined || isNewerConfig(device.config, cached.config)
      ? device
      : { ...device, config: cached.config };
  queryClient.setQueryData<DevicesResponse>(queryKeys.devices, data => {
    if (data === undefined) {
      return data;
    }
    const cached = data.devices.find(({ id }) => id === device.id);
    return {
      ...data,
      devices: upsertById(data.devices, merge(cached), 'start'),
    };
  });
  queryClient.setQueryData<Device>(queryKeys.device(device.id), merge);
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

function addAlerts(alerts: Alert[], added: readonly Alert[]): Alert[] {
  let next = alerts;
  for (const alert of added) {
    next = upsertById(next, alert, 'start');
  }
  return [...next].sort(compareAlerts);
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

/**
 * Put `pet` in the community lists it belongs to and take it out of the
 * others: it may have moved out of an area, or been found.
 */
function setCommunityPet(queryClient: QueryClient, pet: CommunityPet): void {
  const lists = queryClient.getQueriesData<CommunityPetsResponse>({
    queryKey: queryKeys.communityPetsScope,
  });
  for (const [queryKey, data] of lists) {
    // See `queryKeys.communityPets`.
    const filter = queryKey[2] as CommunityFilter | undefined;
    if (data === undefined || filter === undefined) {
      continue;
    }
    const index = data.pets.findIndex(({ pet_id }) => pet_id === pet.pet_id);
    const pets = [...data.pets];
    if (!matchesCommunityFilter(pet, filter)) {
      if (index === -1) {
        continue;
      }
      pets.splice(index, 1);
    } else if (index === -1) {
      pets.unshift(pet);
    } else {
      pets[index] = pet;
    }
    queryClient.setQueryData<CommunityPetsResponse>(queryKey, {
      ...data,
      pets,
    });
  }
}

function removeCommunityPet(queryClient: QueryClient, petId: Uuid): void {
  queryClient.setQueriesData<CommunityPetsResponse>(
    { queryKey: queryKeys.communityPetsScope },
    data =>
      data === undefined
        ? data
        : { ...data, pets: data.pets.filter(pet => pet.pet_id !== petId) },
  );
}

/** Like `setCommunityPet`: it may have been moved, or be over. */
export function setCommunityReport(
  queryClient: QueryClient,
  report: CommunityReport,
): void {
  const lists = queryClient.getQueriesData<CommunityReportsResult>({
    queryKey: queryKeys.communityReportsScope,
  });
  for (const [queryKey, data] of lists) {
    // See `queryKeys.communityReports`.
    const filter = queryKey[2] as CommunityReportsFilter | undefined;
    if (data === undefined || filter === undefined) {
      continue;
    }
    queryClient.setQueryData<CommunityReportsResult>(queryKey, {
      ...data,
      reports: matchesReportsFilter(report, filter)
        ? upsertById(data.reports, report, 'start')
        : data.reports.filter(({ id }) => id !== report.id),
    });
  }
}

function updateReports(
  queryClient: QueryClient,
  update: (reports: CommunityReport[]) => CommunityReport[],
): void {
  queryClient.setQueriesData<CommunityReportsResult>(
    { queryKey: queryKeys.communityReportsScope },
    data =>
      data === undefined ? data : { ...data, reports: update(data.reports) },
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
    case 'community_pet_updated':
      setCommunityPet(queryClient, event.pet);
      return;
    case 'community_pet_removed':
      removeCommunityPet(queryClient, event.pet_id);
      return;
    case 'community_report_created':
    case 'community_report_updated':
      setCommunityReport(queryClient, event.report);
      queryClient.invalidateQueries({
        queryKey: queryKeys.communityReport(event.report.id),
      });
      return;
    case 'community_report_resolved':
      updateReports(queryClient, reports =>
        reports.filter(({ id }) => id !== event.report_id),
      );
      // Off the map, nothing shows it: no need to ask for it now.
      queryClient.invalidateQueries({
        queryKey: queryKeys.communityReport(event.report_id),
        refetchType: 'none',
      });
      return;
    case 'community_report_update_added':
      updateReports(queryClient, reports =>
        reports.map(report =>
          report.id === event.report_id
            ? { ...report, update_count: report.update_count + 1 }
            : report,
        ),
      );
      // Both reports show a link between them.
      for (const id of [event.report_id, event.update.linked_report?.id]) {
        if (id !== undefined) {
          queryClient.invalidateQueries({
            queryKey: queryKeys.communityReport(id),
          });
        }
      }
      return;
  }
}

type EventSource = {
  subscribe(listener: (event: WsEvent) => void): () => void;
};

/** Apply every event of `socket` to `queryClient`; returns the unsubscribe function. */
export function syncQueryCache(
  socket: EventSource,
  queryClient: QueryClient,
): () => void {
  return socket.subscribe(event => applyWsEvent(queryClient, event));
}

/** The same for the public Lost & Found feed, which only knows about reports. */
export function syncReportsCache(
  socket: EventSource,
  queryClient: QueryClient,
): () => void {
  return socket.subscribe(event => {
    if (event.type === 'connected') {
      queryClient.invalidateQueries({
        queryKey: queryKeys.communityReportsScope,
      });
      queryClient.invalidateQueries({
        queryKey: queryKeys.communityReportScope,
      });
    } else {
      applyWsEvent(queryClient, event);
    }
  });
}
