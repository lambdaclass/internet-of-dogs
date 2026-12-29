/**
 * JSON contracts of the Internet of Dogs backend (`/health`, `/api/v1/*` and
 * the live-update WebSockets), mirrored 1:1 from the Elixir encoders:
 *
 * - `backend/lib/internet_of_dogs/domain/*.ex` (`to_json/1` of each module),
 * - `backend/lib/internet_of_dogs_web/controllers/*.ex` (response envelopes),
 * - `backend/lib/internet_of_dogs/events.ex` (WebSocket frames).
 *
 * Field names, order and nullability follow the backend exactly. Response
 * types describe what the server sends; `*Payload` / `*Patch` types describe
 * what it accepts. Keep this file in sync when a backend encoder changes.
 */

// Scalars --------------------------------------------------------------------

/** A lowercase, hyphenated UUID string, e.g. `"8b9c…-…"`. */
export type Uuid = string;

/** An RFC 3339 timestamp string as written by `Domain.Time.to_rfc3339/1`. */
export type Rfc3339 = string;

/** Every error response body: `{"error": "<message>"}` (`Responses.error/3`). */
export interface ApiErrorBody {
  error: string;
}

// Health ---------------------------------------------------------------------

/**
 * `GET /health` (`HealthController`): `200` when the database answers
 * `SELECT 1` within 2 s, otherwise `503` with the degraded body.
 */
export type HealthStatus =
  | { status: 'ok'; database: 'connected' }
  | { status: 'degraded'; database: 'disconnected' };

// Owners and authentication --------------------------------------------------

/** `Domain.Owner.role/0`: every account owns its devices; admins also run the platform. */
export type OwnerRole = 'owner' | 'admin';

/** `Domain.Owner.to_json/1`, sent only to the owner itself (and admins). */
export interface Owner {
  id: Uuid;
  email: string;
  display_name: string;
  /** Optional public name shown next to the owner's pets on the community map. */
  community_handle: string | null;
  role: OwnerRole;
  created_at: Rfc3339;
}

/** `GET`/`PATCH /api/v1/auth/me` (`AuthController.me_response/2`). */
export interface MeResponse {
  owner: Owner;
  demo_mode: boolean;
}

/**
 * `PATCH /api/v1/auth/me`. The only editable field; `null` clears the handle
 * (a blank string is rejected), 1 to 40 code points after trimming. An empty
 * object or any other key is `400`.
 */
export interface ProfilePatch {
  community_handle: string | null;
}

/** Sign-in providers, in the backend's order (`InternetOfDogs.OAuth`). */
export type AuthProviderName = 'google' | 'apple';

/** `GET /api/v1/auth/providers` (`OAuthController.providers/2`). */
export interface AuthProviders {
  /** Only the providers configured on this server. */
  providers: AuthProviderName[];
  demo_mode: boolean;
  dev_auth_enabled: boolean;
}

/** `Domain.Owner.demo_account_to_json/1`. */
export interface DemoAccount {
  email: string;
  display_name: string;
  pet_count: number;
  role: OwnerRole;
}

/** `GET /api/v1/auth/demo-accounts` (`404` unless `DEMO_MODE` is on). */
export interface DemoAccountsResponse {
  demo_mode: true;
  accounts: DemoAccount[];
}

/** `POST /api/v1/auth/demo-login`: only existing `@demo.local` accounts. */
export interface DemoLoginPayload {
  email: string;
}

/**
 * `POST /api/v1/auth/dev-session` (`DEV_AUTH_ENABLED`, never in production).
 * A new account without `display_name` is named after the email's local part.
 */
export interface DevSessionPayload {
  email: string;
  display_name?: string | null;
}

/**
 * The body of a successful demo login, development session or mobile code
 * exchange (`AuthController.session_response/4`,
 * `OAuthController.mobile_exchange/2`). `session_token` is the `pts_...`
 * Bearer token; demo and development sign-ins also set it as the
 * `pt_session` cookie for browsers (the mobile exchange sets no cookie).
 */
export interface SessionResponse {
  owner: Owner;
  session_token: string;
}

/**
 * `POST /api/v1/auth/oauth/mobile-exchange`: the single-use `ptm_...` code
 * that a sign-in started with `return_to=mobile` hands to the app on
 * `internetofdogs://auth/callback?code=...` (`OAuth.MobileCode`). It works
 * once, for 2 minutes, and only with the PKCE verifier whose
 * `code_challenge` started the sign-in; anything else is `401`.
 */
export interface MobileExchangePayload {
  code: string;
  code_verifier: string;
}

/**
 * Why a Google or Apple sign-in failed, as the callback reports it
 * (`?auth_error=<code>`, `OAuth.error_code/1`, `OAuth.provider_error_code/1`).
 */
export type AuthErrorCode =
  | 'cancelled'
  | 'invalid_state'
  | 'unverified_email'
  | 'provider_error'
  | 'account_conflict';

// Devices --------------------------------------------------------------------

/** `Domain.DeviceConfig.tracking_mode/0`: the collar's wake cadence. */
export type TrackingMode = 'normal' | 'live' | 'eco';

/** `Domain.Battery.tier/0`, with hysteresis (low <= 20 %, critical <= 10 %). */
export type BatteryTier = 'normal' | 'low' | 'critical';

/**
 * `Domain.Sharing.visibility/0`: who else sees the pet on the community map.
 * `community` = always, `lost_only` = only while reported lost (the default),
 * `private` = never.
 */
export type MapVisibility = 'community' | 'private' | 'lost_only';

/** `Domain.DeviceConfig.to_json/1`, fields in protocol order. */
export interface DeviceConfig {
  device_id: Uuid;
  config_version: number;
  tracking_mode: TrackingMode;
  normal_interval_s: number;
  live_interval_s: number;
  eco_interval_s: number;
  stationary_max_interval_s: number;
  stationary_radius_m: number;
  gnss_timeout_warm_s: number;
  gnss_timeout_cold_s: number;
  max_batches_per_wake: number;
}

/** The fields `PATCH /api/v1/devices/:id/config` may change (`DeviceConfig.editable_fields/0`). */
export type DeviceConfigEditableField = Exclude<
  keyof DeviceConfig,
  'device_id' | 'config_version'
>;

/**
 * `PATCH /api/v1/devices/:id/config`. Present fields must be non-null; an
 * empty patch is `400`. Integer bounds and cross-field rules are in
 * `limits.ts` (`DEVICE_CONFIG_BOUNDS`).
 */
export type DeviceConfigPatch = Partial<
  Pick<DeviceConfig, DeviceConfigEditableField>
>;

/** `Domain.Device.to_json/1`. Never carries the collar token or the owner id. */
export interface Device {
  id: Uuid;
  name: string;
  hardware_id: string;
  created_at: Rfc3339;
  /** Whether the collar must authenticate its uploads with a `ptk_` token. */
  has_token: boolean;
  battery_tier: BatteryTier;
  config: DeviceConfig;
  map_visibility: MapVisibility;
  /** Whether the community map shows a ~150 m position while the pet is not lost. */
  approximate_location: boolean;
  /** Reported lost; the report stops counting at `lost_expires_at` even while still `true`. */
  is_lost: boolean;
  lost_since: Rfc3339 | null;
  lost_expires_at: Rfc3339 | null;
  /** Marked by the owner: `GET /api/v1/devices` lists favorites first. */
  is_favorite: boolean;
  /** When the owner last asked the collar to ring; `null` if never. */
  ring_requested_at: Rfc3339 | null;
}

/**
 * `POST /api/v1/devices` (`201`, `Device.with_token_to_json/2`): the only
 * response that ever carries the new collar token (`ptk_...`).
 */
export interface DeviceWithToken extends Device {
  device_token: string;
}

/** `GET /api/v1/devices`: the caller's devices only. */
export interface DevicesResponse {
  devices: Device[];
}

/**
 * `POST /api/v1/devices`. `map_visibility` defaults to `lost_only` and
 * `approximate_location` to `true`; when present they must not be `null`.
 */
export interface DeviceCreatePayload {
  name: string;
  hardware_id: string;
  map_visibility?: MapVisibility;
  approximate_location?: boolean;
}

/** `POST /api/v1/devices/:id/rotate-token`. The old token stops working immediately. */
export interface RotateTokenResponse {
  device_id: Uuid;
  device_token: string;
}

/** `PATCH /api/v1/devices/:id/sharing` (non-null when present, not empty). */
export interface SharingPatch {
  map_visibility?: MapVisibility;
  approximate_location?: boolean;
}

/**
 * `POST /api/v1/devices/:id/lost`. The body is optional: without
 * `ttl_hours` the report lasts 24 h (1 to 168 allowed).
 */
export interface LostReportPayload {
  ttl_hours?: number;
}

/**
 * `PATCH /api/v1/devices/:id/favorite` (`Domain.Device.decode_favorite_patch/1`):
 * required and non-null; any other key is `400`. Answers the device.
 */
export interface FavoritePatch {
  is_favorite: boolean;
}

/**
 * `POST /api/v1/devices/:id/ring` (`202`): the request was recorded, which
 * says nothing about whether the collar has rung. `429` with `Retry-After`
 * while the cooldown of the previous request runs.
 */
export interface RingResponse {
  device: Device;
  ring_requested_at: Rfc3339;
  delivery: 'queued';
  /** `RING_COOLDOWN_SECONDS` in `limits.ts`. */
  cooldown_seconds: number;
}

// Telemetry ------------------------------------------------------------------

/** `Domain.Telemetry.to_json/1`: one stored fix. */
export interface TelemetryPoint {
  device_id: Uuid;
  recorded_at: Rfc3339;
  received_at: Rfc3339;
  latitude: number;
  longitude: number;
  altitude_m: number | null;
  accuracy_m: number | null;
  speed_mps: number | null;
  battery_pct: number | null;
  signal_rssi: number | null;
}

/** `GET /api/v1/devices/:id/latest` (`404 No telemetry found for device` when there is none). */
export interface LatestTelemetryResponse {
  telemetry: TelemetryPoint;
}

/** `GET /api/v1/devices/:id/history`, oldest first. */
export interface HistoryResponse {
  device_id: Uuid;
  count: number;
  points: TelemetryPoint[];
}

/**
 * Query of `GET /api/v1/devices/:id/history`. `from`/`to` are inclusive
 * RFC 3339 bounds (a `Date` is sent as `toISOString()`); `limit` is 1 to
 * 5000 (default 500).
 */
export interface HistoryQuery {
  from?: Rfc3339 | Date;
  to?: Rfc3339 | Date;
  limit?: number;
}

/** `Domain.Geofence.status_to_json/1`: the pet versus one active safe zone. */
export interface GeofenceStatus {
  safe_zone_id: Uuid;
  name: string;
  inside: boolean;
  /** Rounded to 2 decimals; from a circle's center, or from a polygon's boundary (0 inside). */
  distance_m: number;
}

// Safe zones -----------------------------------------------------------------

/** `Domain.Polygon.vertex/0` (`{"lat", "lng"}`). */
export interface PolygonVertex {
  lat: number;
  lng: number;
}

/** The shape of a zone is fixed when it is created. */
export type SafeZoneShape = 'circle' | 'polygon';

interface SafeZoneCommon {
  id: Uuid;
  device_id: Uuid;
  name: string;
  active: boolean;
  created_at: Rfc3339;
}

/** `Domain.SafeZone.to_json/1` of a circle. */
export interface CircleSafeZone extends SafeZoneCommon {
  shape: 'circle';
  center_lat: number;
  center_lng: number;
  radius_m: number;
}

/** `Domain.SafeZone.to_json/1` of a polygon: a closed ring (last vertex repeats the first). */
export interface PolygonSafeZone extends SafeZoneCommon {
  shape: 'polygon';
  vertices: PolygonVertex[];
}

/** A safe zone (geofence), discriminated by `shape`. */
export type SafeZone = CircleSafeZone | PolygonSafeZone;

/** `GET /api/v1/devices/:id/safe-zones`. */
export interface SafeZonesResponse {
  safe_zones: SafeZone[];
}

/**
 * `POST /api/v1/devices/:id/safe-zones` for a circle. `shape` defaults to
 * `"circle"`; `radius_m` must be > 0 and <= 100 000.
 */
export interface CircleSafeZoneCreatePayload {
  name: string;
  shape?: 'circle';
  center_lat: number;
  center_lng: number;
  radius_m: number;
  vertices?: never;
}

/**
 * `POST /api/v1/devices/:id/safe-zones` for a polygon: 4 to 256 entries,
 * closed ring. The mobile UI renders polygons but does not create them (#57).
 */
export interface PolygonSafeZoneCreatePayload {
  name: string;
  shape: 'polygon';
  vertices: PolygonVertex[];
  center_lat?: never;
  center_lng?: never;
  radius_m?: never;
}

/** A zone creation body. Zones are created `active`. */
export type SafeZoneCreatePayload =
  | CircleSafeZoneCreatePayload
  | PolygonSafeZoneCreatePayload;

interface SafeZonePatchCommon {
  name?: string;
  active?: boolean;
}

/** `PATCH .../safe-zones/:zone_id` of a circle zone. */
export interface CircleSafeZonePatchPayload extends SafeZonePatchCommon {
  /** Only asserts the expected shape; it can never change. */
  shape?: 'circle';
  center_lat?: number;
  center_lng?: number;
  radius_m?: number;
  vertices?: never;
}

/** `PATCH .../safe-zones/:zone_id` of a polygon zone. */
export interface PolygonSafeZonePatchPayload extends SafeZonePatchCommon {
  /** Only asserts the expected shape; it can never change. */
  shape?: 'polygon';
  vertices?: PolygonVertex[];
  center_lat?: never;
  center_lng?: never;
  radius_m?: never;
}

/**
 * A partial zone update (`Domain.SafeZone.validate_patch/1`). Present fields
 * must be non-null, an empty patch is `400`, and circle and polygon fields
 * cannot be mixed.
 */
export type SafeZonePatchPayload =
  | CircleSafeZonePatchPayload
  | PolygonSafeZonePatchPayload;

// Alerts ---------------------------------------------------------------------

/** `Domain.Alert.alert_type/0`. */
export type AlertType =
  | 'exited_safe_zone'
  | 'entered_safe_zone'
  | 'low_battery'
  | 'critical_battery';

/** `Domain.Alert.to_json/1`. */
export interface Alert {
  id: Uuid;
  device_id: Uuid;
  /** `null` for battery alerts. */
  safe_zone_id: Uuid | null;
  alert_type: AlertType;
  message: string;
  latitude: number;
  longitude: number;
  recorded_at: Rfc3339;
  created_at: Rfc3339;
  acknowledged_at: Rfc3339 | null;
}

/** `GET /api/v1/devices/:id/alerts`, newest first. */
export interface AlertsResponse {
  device_id: Uuid;
  alerts: Alert[];
}

/** Query of `GET /api/v1/devices/:id/alerts`: `limit` 1 to 500 (default 50). */
export interface AlertsQuery {
  limit?: number;
}

// Community map --------------------------------------------------------------

/** `Domain.Community.status/1`. */
export type CommunityPetStatus = 'lost' | 'community';

/** `Domain.Community.to_json/1`: what another owner sees of a pet. */
export interface CommunityPet {
  pet_id: Uuid;
  name: string;
  owner_handle: string | null;
  status: CommunityPetStatus;
  is_lost: boolean;
  latitude: number;
  longitude: number;
  is_approximate: boolean;
  /** `150` for approximate positions, `null` for exact ones. */
  approximate_radius_m: number | null;
  recorded_at: Rfc3339;
}

/** `GET /api/v1/community/pets` (never includes the caller's own pets). */
export interface CommunityPetsResponse {
  pets: CommunityPet[];
}

/**
 * A bounding-box filter. The backend requires `min_lng <= max_lng`, so a
 * viewport that crosses the antimeridian must be split by the caller.
 */
export interface CommunityBoundingBox {
  min_lat: number;
  max_lat: number;
  min_lng: number;
  max_lng: number;
}

/** A circular filter: `radius_m` > 0 and <= 100 000. */
export interface CommunityCircle {
  lat: number;
  lng: number;
  radius_m: number;
}

/** Query of `GET /api/v1/community/pets`: at most one spatial filter. */
export interface CommunityPetsQuery {
  lost_only?: boolean;
  /** 1 to 500 (default 200). */
  limit?: number;
  area?: CommunityBoundingBox | CommunityCircle;
}

/**
 * `Domain.CommunityReport.kind/0`: its reporter misses the dog, or came across
 * it.
 */
export type CommunityReportKind = 'lost' | 'found';

/** `Domain.CommunityReport.status/0`. Lists only have the first two. */
export type CommunityReportStatus =
  | 'active'
  | 'reunited'
  | 'expired'
  | 'removed';

/** `Domain.CommunityReport` `@sizes`. */
export type DogSize = 'small' | 'medium' | 'large' | 'unknown';

/** `Domain.CommunityReport` `@collar_answers`: whether the dog wears a collar. */
export type CollarAnswer = 'yes' | 'no' | 'unknown';

/** `Domain.CommunityReport` `@custody_states`: where a found dog is now. */
export type CustodyState = 'with_finder' | 'roaming';

/** `Domain.CommunityReport.photo_to_json/2`. */
export interface CommunityReportPhoto {
  id: Uuid;
  content_type: 'image/jpeg' | 'image/png' | 'image/webp';
  /** Public, and relative to the API's origin. */
  url: string;
}

/**
 * `Domain.CommunityReport.summary_to_json/1`: a dog somebody lost or found, as
 * the list and the live events show it. Only `CommunityReportDetail` says how
 * to reach who reported it.
 */
export interface CommunityReport {
  id: Uuid;
  kind: CommunityReportKind;
  status: CommunityReportStatus;
  pet_name: string | null;
  size: DogSize;
  colors: string;
  breed: string | null;
  has_collar: CollarAnswer;
  /** `null` when unsaid, and for every lost dog. */
  custody_state: CustodyState | null;
  description: string;
  latitude: number;
  longitude: number;
  location_note: string | null;
  /** When the dog was last seen, or found. */
  observed_at: Rfc3339;
  created_at: Rfc3339;
  updated_at: Rfc3339;
  expires_at: Rfc3339;
  /** The pet of a linked collar, while that pet is itself public. */
  linked_pet_id: Uuid | null;
  photos: CommunityReportPhoto[];
  update_count: number;
}

/** `Domain.CommunityReport.update_kind/0`. */
export type CommunityReportUpdateKind = 'comment' | 'sighting' | 'match_link';

/** `Domain.CommunityReport.update_to_json/1`: what somebody added to a report. */
export interface CommunityReportUpdate {
  id: Uuid;
  kind: CommunityReportUpdateKind;
  author_name: string;
  body: string;
  /** The place and time of a `sighting`; `null` for the other kinds. */
  latitude: number | null;
  longitude: number | null;
  observed_at: Rfc3339 | null;
  created_at: Rfc3339;
  /** The other report of a `match_link`. */
  linked_report: Pick<
    CommunityReport,
    'id' | 'kind' | 'status' | 'pet_name'
  > | null;
}

/** `Domain.CommunityReport.detail_to_json/3`. */
export interface CommunityReportDetail extends CommunityReport {
  /** `null` too once the report has ended, except for who manages it. */
  contact_name: string | null;
  contact_info: string | null;
  /** Posted by the caller, who alone can edit it or mark the dog as reunited. */
  can_manage: boolean;
  /** Oldest first. */
  updates: CommunityReportUpdate[];
}

/**
 * `Domain.CommunityReport.lost_pet_to_json/1`: a pet reported lost with its
 * collar, as anyone can see it.
 */
export type PublicLostPet = Pick<
  CommunityPet,
  | 'pet_id'
  | 'name'
  | 'latitude'
  | 'longitude'
  | 'is_approximate'
  | 'approximate_radius_m'
  | 'recorded_at'
>;

/** `GET /api/v1/community/reports`, newest first. */
export interface CommunityReportsResponse {
  reports: CommunityReport[];
  /** Empty when only found or reunited dogs were asked for. */
  lost_pets: PublicLostPet[];
}

/** `GET` and `PATCH /api/v1/community/reports/:id`, and `POST .../resolve`. */
export interface CommunityReportResponse {
  report: CommunityReportDetail;
}

/** `POST /api/v1/community/reports` (`201`). */
export interface CommunityReportCreatedResponse
  extends CommunityReportResponse {
  /** `crt_...`, only without a session: the app always has one. */
  management_token?: string;
}

/** Query of `GET /api/v1/community/reports`: at most one spatial filter. */
export interface CommunityReportsQuery {
  /** Both kinds without it. */
  kind?: CommunityReportKind;
  /** `active` without it. */
  status?: 'active' | 'reunited';
  /** 1 to 500 (default 200). */
  limit?: number;
  area?: CommunityBoundingBox | CommunityCircle;
}

/** A photo of a new report: the declared type must be the one its bytes have. */
export interface CommunityReportPhotoPayload {
  content_type: CommunityReportPhoto['content_type'];
  /** Standard alphabet, padded. */
  data_base64: string;
}

/**
 * `POST /api/v1/community/reports` with a session. The bounds are in
 * `limits.ts`; optional fields may be `null`. Not offered by the app yet:
 * `linked_device_id`.
 */
export interface CommunityReportCreatePayload {
  kind: CommunityReportKind;
  /** Required for a lost dog. */
  pet_name?: string | null;
  size: DogSize;
  colors: string;
  breed?: string | null;
  /** `unknown` without it. */
  has_collar?: CollarAnswer | null;
  /** Only for a found dog. */
  custody_state?: CustodyState | null;
  description: string;
  latitude: number;
  longitude: number;
  location_note?: string | null;
  /** Within the last year, and not in the future. */
  observed_at: Rfc3339;
  contact_name?: string | null;
  contact_info?: string | null;
  photos?: CommunityReportPhotoPayload[] | null;
}

/**
 * `PATCH /api/v1/community/reports/:id` (`Domain.CommunityReport`
 * `@editable_fields`): neither the kind of report nor its photos can change.
 * `null` clears a field that may be empty. An empty patch is `400`, and so is
 * one with `latitude` but not `longitude`, or the reverse.
 */
export type CommunityReportPatch = Partial<
  Pick<
    CommunityReportDetail,
    | 'pet_name'
    | 'size'
    | 'colors'
    | 'breed'
    | 'has_collar'
    | 'custody_state'
    | 'description'
    | 'latitude'
    | 'longitude'
    | 'location_note'
    | 'observed_at'
    | 'contact_name'
    | 'contact_info'
  >
>;

/**
 * `POST /api/v1/community/reports/:id/updates` with a session. The bounds are
 * in `limits.ts`.
 */
export type CommunityReportUpdatePayload = {
  body: string;
  /** Without it, the owner's community handle, or else `Member`. */
  author_name?: string | null;
} & (
  | { kind: 'comment' }
  | {
      kind: 'sighting';
      latitude: number;
      longitude: number;
      /** Now without it; within the last year, and not in the future. */
      observed_at?: Rfc3339 | null;
    }
  | {
      kind: 'match_link';
      /** An active report of the other kind, which may be the same dog. */
      linked_report_id: Uuid;
    }
);

/** `POST /api/v1/community/reports/:id/updates` (`201`). */
export interface CommunityReportUpdateResponse {
  update: CommunityReportUpdate;
}

/** `POST /api/v1/community/reports/:id/flag`: the same however often it is flagged. */
export interface CommunityReportFlagResponse {
  flagged: true;
}

// Native push ----------------------------------------------------------------

/** `Domain.MobilePushToken.platform/0`. */
export type MobilePlatform = 'ios' | 'android';

/** `Domain.MobilePushToken.provider/0` (Expo is the only provider so far). */
export type MobilePushProvider = 'expo';

/** `Domain.MobilePushToken.to_json/1` (no owner id). */
export interface MobilePushToken {
  id: Uuid;
  platform: MobilePlatform;
  provider: MobilePushProvider;
  token: string;
  device_label: string | null;
  created_at: Rfc3339;
  updated_at: Rfc3339;
}

/** `GET /api/v1/push/mobile-tokens`. */
export interface MobilePushTokensResponse {
  tokens: MobilePushToken[];
}

/**
 * `POST /api/v1/push/mobile-tokens` (`201`). Registering the same token again
 * updates it and keeps its id; one of another account moves to this one.
 * `token` is `ExponentPushToken[...]` or
 * `ExpoPushToken[...]` (<= 512 chars); `provider` defaults to `expo`;
 * a blank `device_label` is stored as `null` (<= 120 chars).
 */
export interface MobilePushTokenPayload {
  platform: MobilePlatform;
  token: string;
  provider?: MobilePushProvider | null;
  device_label?: string | null;
}

/**
 * The `data` of an alert's Expo push message (`DeliveryWorker.expo_fields/3`),
 * for deep linking. Android delivers it on channel `geofence_alerts` or
 * `battery_alerts`.
 */
export interface AlertPushData {
  alert_id: Uuid;
  device_id: Uuid;
  safe_zone_id: Uuid | null;
  alert_type: AlertType;
  recorded_at: Rfc3339;
}

/** Android notification channels the app must create (`DeliveryWorker.expo_channel_id/1`). */
export type AndroidNotificationChannel = 'geofence_alerts' | 'battery_alerts';

// Live updates (WebSocket) ---------------------------------------------------

/**
 * The text frame a client sends as an application-level heartbeat; the
 * server answers `{"type": "pong"}` and ignores every other client frame.
 */
export const LIVE_SOCKET_PING = 'ping';

/** The first frame of every connection: every event published afterwards is delivered. */
export interface ConnectedEvent {
  type: 'connected';
}

export interface PongEvent {
  type: 'pong';
}

export interface DeviceCreatedEvent {
  type: 'device_created';
  device: Device;
}

/** A device's sharing settings, lost report, favorite flag or ring request changed. */
export interface DeviceUpdatedEvent {
  type: 'device_updated';
  device: Device;
}

export interface DeviceDeletedEvent {
  type: 'device_deleted';
  device_id: Uuid;
}

/** A device's remote configuration changed (new `config_version`). */
export interface ConfigUpdatedEvent {
  type: 'config_updated';
  config: DeviceConfig;
}

export interface SafeZoneCreatedEvent {
  type: 'safe_zone_created';
  safe_zone: SafeZone;
}

export interface SafeZoneUpdatedEvent {
  type: 'safe_zone_updated';
  safe_zone: SafeZone;
}

export interface SafeZoneDeletedEvent {
  type: 'safe_zone_deleted';
  device_id: Uuid;
  safe_zone_id: Uuid;
}

/**
 * One stored point (`Ingest.to_json_fields/1`); a batch upload publishes one
 * frame per accepted point, oldest first.
 */
export interface TelemetryEvent {
  type: 'telemetry';
  telemetry: TelemetryPoint;
  geofence_status: GeofenceStatus[];
  alerts_triggered: Alert[];
}

export interface AlertAcknowledgedEvent {
  type: 'alert_acknowledged';
  device_id: Uuid;
  alert: Alert;
}

/** Another owner's pet appeared on, or changed on, the community map (`/api/v1/ws` only). */
export interface CommunityPetUpdatedEvent {
  type: 'community_pet_updated';
  pet: CommunityPet;
}

/** Another owner's pet left the community map (`/api/v1/ws` only). */
export interface CommunityPetRemovedEvent {
  type: 'community_pet_removed';
  pet_id: Uuid;
}

/** A Lost & Found report was posted (`/api/v1/community/ws` only). */
export interface CommunityReportCreatedEvent {
  type: 'community_report_created';
  report: CommunityReport;
}

/** A Lost & Found report was edited (`/api/v1/community/ws` only). */
export interface CommunityReportUpdatedEvent {
  type: 'community_report_updated';
  report: CommunityReport;
}

/** A Lost & Found report left the map (`/api/v1/community/ws` only). */
export interface CommunityReportResolvedEvent {
  type: 'community_report_resolved';
  report_id: Uuid;
  /** `removed`: by a platform admin. */
  status: 'reunited' | 'removed';
}

/** Somebody added to a Lost & Found report (`/api/v1/community/ws` only). */
export interface CommunityReportUpdateAddedEvent {
  type: 'community_report_update_added';
  report_id: Uuid;
  update: CommunityReportUpdate;
}

/**
 * Every JSON frame the server sends: on `GET /api/v1/ws`, about all of the
 * owner's devices and other owners' pets; on `GET /api/v1/devices/:id/ws`,
 * about that device only; and on `GET /api/v1/community/ws`, which is public,
 * about Lost & Found reports only.
 */
export type LiveEvent =
  | ConnectedEvent
  | PongEvent
  | DeviceCreatedEvent
  | DeviceUpdatedEvent
  | DeviceDeletedEvent
  | ConfigUpdatedEvent
  | SafeZoneCreatedEvent
  | SafeZoneUpdatedEvent
  | SafeZoneDeletedEvent
  | TelemetryEvent
  | AlertAcknowledgedEvent
  | CommunityPetUpdatedEvent
  | CommunityPetRemovedEvent
  | CommunityReportCreatedEvent
  | CommunityReportUpdatedEvent
  | CommunityReportResolvedEvent
  | CommunityReportUpdateAddedEvent;

export type LiveEventType = LiveEvent['type'];
