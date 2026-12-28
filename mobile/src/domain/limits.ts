/**
 * Validation bounds enforced by the backend, so forms can reject bad input
 * before a round trip. Every value is copied from the module named next to
 * it; the backend stays the source of truth and still answers `400`.
 */

import type { DeviceConfigEditableField } from './types';

type IntervalField = Exclude<DeviceConfigEditableField, 'tracking_mode'>;

/**
 * Inclusive `[min, max]` of each integer config field
 * (`Domain.DeviceConfig` `@bounds`). Cross-field rules, checked after
 * merging a patch onto the current config:
 * `live_interval_s <= normal_interval_s <= eco_interval_s`,
 * `normal_interval_s <= stationary_max_interval_s`,
 * `gnss_timeout_warm_s <= gnss_timeout_cold_s`.
 */
export const DEVICE_CONFIG_BOUNDS: Readonly<
  Record<IntervalField, readonly [min: number, max: number]>
> = {
  normal_interval_s: [60, 3600],
  live_interval_s: [15, 300],
  eco_interval_s: [300, 7200],
  stationary_max_interval_s: [60, 7200],
  stationary_radius_m: [5, 500],
  gnss_timeout_warm_s: [10, 300],
  gnss_timeout_cold_s: [10, 300],
  max_batches_per_wake: [1, 32],
};

/** `Domain.SafeZone.max_radius_m/0`; a radius must be > 0 and at most this. */
export const SAFE_ZONE_MAX_RADIUS_M = 100_000;

/** `Domain.Polygon`: entries of a closed ring, closing vertex included. */
export const POLYGON_MIN_VERTICES = 4;
export const POLYGON_MAX_VERTICES = 256;

/** `Domain.Device`: lost report duration in hours. */
export const LOST_TTL_DEFAULT_HOURS = 24;
export const LOST_TTL_MAX_HOURS = 168;
/** The durations the app offers. */
export const LOST_TTL_OPTIONS_HOURS = [24, 48, 72] as const;

/** `Domain.Device.ring_cooldown_seconds/0`: between two ring requests for one collar. */
export const RING_COOLDOWN_SECONDS = 15;

/** `Domain.Owner`: lengths in Unicode code points, after trimming. */
export const COMMUNITY_HANDLE_MAX_LENGTH = 40;
export const DISPLAY_NAME_MAX_LENGTH = 60;

/** `Domain.QueryParams`: `limit` defaults and maxima of the read endpoints. */
export const HISTORY_LIMIT_DEFAULT = 500;
export const HISTORY_LIMIT_MAX = 5000;
export const ALERTS_LIMIT_DEFAULT = 50;
export const ALERTS_LIMIT_MAX = 500;
export const COMMUNITY_LIMIT_DEFAULT = 200;
export const COMMUNITY_LIMIT_MAX = 500;
export const COMMUNITY_MAX_RADIUS_M = 100_000;

/**
 * `Domain.CommunityReport` `@text_limits`: lengths in Unicode code points,
 * after trimming.
 */
export const REPORT_PET_NAME_MAX_LENGTH = 80;
export const REPORT_COLORS_MAX_LENGTH = 120;
export const REPORT_BREED_MAX_LENGTH = 80;
export const REPORT_DESCRIPTION_MAX_LENGTH = 1000;
export const REPORT_LOCATION_NOTE_MAX_LENGTH = 200;
export const REPORT_CONTACT_NAME_MAX_LENGTH = 80;
export const REPORT_CONTACT_INFO_MIN_LENGTH = 3;
export const REPORT_CONTACT_INFO_MAX_LENGTH = 160;
/** Of a comment or a sighting: `body` and `author_name`. */
export const REPORT_UPDATE_BODY_MAX_LENGTH = 600;
export const REPORT_AUTHOR_NAME_MAX_LENGTH = 60;
/** `Domain.Photo` `@max_photos` and `@max_bytes` (each photo, before base64). */
export const REPORT_MAX_PHOTOS = 3;
export const REPORT_PHOTO_MAX_BYTES = 2 * 1024 * 1024;
/** `Domain.CommunityReport` `@ttl_minutes`: how long a report stays on the map. */
export const REPORT_TTL_DAYS = 30;
/** `Domain.CommunityReport`: `limit` of the list. */
export const COMMUNITY_REPORTS_LIMIT_DEFAULT = 200;
export const COMMUNITY_REPORTS_LIMIT_MAX = 500;

/** `Domain.MobilePushToken`. */
export const PUSH_TOKEN_MAX_LENGTH = 512;
export const PUSH_DEVICE_LABEL_MAX_LENGTH = 120;
