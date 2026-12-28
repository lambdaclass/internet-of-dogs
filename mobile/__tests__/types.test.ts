/**
 * The discriminated unions of `src/domain/types.ts`. The `@ts-expect-error`
 * lines are checked by `tsc --noEmit`: each one must stay a type error.
 */

import type {
  CommunityReportCreatePayload,
  CommunityReportUpdatePayload,
  FavoritePatch,
  LiveEvent,
  RingResponse,
  SafeZone,
  SafeZoneCreatePayload,
  SafeZonePatchPayload,
} from '../src/domain/types';

const circle: SafeZone = {
  id: 'z1',
  device_id: 'd1',
  name: 'Home',
  shape: 'circle',
  center_lat: -34.6,
  center_lng: -58.4,
  radius_m: 120,
  active: true,
  created_at: '2026-12-22T10:00:00Z',
};

const polygon: SafeZone = {
  id: 'z2',
  device_id: 'd1',
  name: 'Park',
  shape: 'polygon',
  vertices: [
    { lat: 0, lng: 0 },
    { lat: 0, lng: 1 },
    { lat: 1, lng: 1 },
    { lat: 0, lng: 0 },
  ],
  active: false,
  created_at: '2026-12-22T10:00:00Z',
};

function describeZone(zone: SafeZone): string {
  switch (zone.shape) {
    case 'circle':
      return `circle r=${zone.radius_m}`;
    case 'polygon':
      return `polygon n=${zone.vertices.length}`;
  }
}

function eventDeviceId(event: LiveEvent): string | null {
  switch (event.type) {
    case 'telemetry':
      return event.telemetry.device_id;
    case 'device_created':
    case 'device_updated':
      return event.device.id;
    case 'config_updated':
      return event.config.device_id;
    case 'safe_zone_created':
    case 'safe_zone_updated':
      return event.safe_zone.device_id;
    case 'device_deleted':
    case 'safe_zone_deleted':
    case 'alert_acknowledged':
      return event.device_id;
    case 'community_pet_updated':
    case 'community_pet_removed':
    case 'community_report_created':
    case 'community_report_updated':
    case 'community_report_resolved':
    case 'community_report_update_added':
    case 'connected':
    case 'pong':
      return null;
  }
}

// Compile-time checks ----------------------------------------------------------

export const circleWithoutShape: SafeZoneCreatePayload = {
  name: 'Yard',
  center_lat: 1,
  center_lng: 2,
  radius_m: 30,
};

// @ts-expect-error a circle needs center_lat, center_lng and radius_m
export const incompleteCircle: SafeZoneCreatePayload = {
  name: 'Yard',
  radius_m: 30,
};

// @ts-expect-error polygon zones take no circle fields
export const mixedCreate: SafeZoneCreatePayload = {
  name: 'Yard',
  shape: 'polygon',
  vertices: [],
  radius_m: 30,
};

// @ts-expect-error a patch cannot mix circle and polygon fields
export const mixedPatch: SafeZonePatchPayload = { radius_m: 50, vertices: [] };

export const pausePatch: SafeZonePatchPayload = { active: false };

export const favorite: FavoritePatch = { is_favorite: false };

// @ts-expect-error is_favorite is required
export const emptyFavorite: FavoritePatch = {};

// @ts-expect-error is_favorite is never null
export const nullFavorite: FavoritePatch = { is_favorite: null };

// @ts-expect-error size, colors and observed_at are required
export const vagueReport: CommunityReportCreatePayload = {
  kind: 'found',
  description: 'Friendly',
  latitude: -34.6,
  longitude: -58.4,
};

// @ts-expect-error a sighting needs its place
export const vagueSighting: CommunityReportUpdatePayload = {
  kind: 'sighting',
  body: 'Running north',
};

export const pinnedComment: CommunityReportUpdatePayload = {
  kind: 'comment',
  body: 'Shared it',
  // @ts-expect-error a comment has no place
  latitude: -34.6,
};

// @ts-expect-error a ring request is only ever queued
export const ringing: RingResponse['delivery'] = 'ringing';

// @ts-expect-error unknown frame types are not LiveEvents
export const unknownEvent: LiveEvent = { type: 'device_moved' };

describe('domain unions', () => {
  it('narrow safe zones by shape', () => {
    expect(describeZone(circle)).toBe('circle r=120');
    expect(describeZone(polygon)).toBe('polygon n=4');
  });

  it('narrow live events by type', () => {
    expect(eventDeviceId({ type: 'device_deleted', device_id: 'd9' })).toBe(
      'd9',
    );
    expect(eventDeviceId({ type: 'community_pet_removed', pet_id: 'p1' })).toBe(
      null,
    );
    expect(eventDeviceId({ type: 'connected' })).toBeNull();
  });
});
