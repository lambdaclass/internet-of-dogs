# Mobile App Plan: iOS & Android (React Native)

This document defines the architecture, functional scope, backend integration, and milestone plan for the **Internet of Dogs** native mobile app (`/mobile`) for **iOS** and **Android** using **React Native**.

---

## 1. Scope & Product Alignment

The mobile app provides functional parity with the web client (`backend/priv/static/`), optimized for mobile field use (searching for a lost pet, real-time escape alerts, quick battery/geofence checks):

- **Owner Authentication:** Sign in with **Google** or **Apple** OAuth (`OAuthController`), plus **Demo Login** (`DEMO_MODE=true`) and **Dev Session** (`DEV_AUTH_ENABLED=true` in non-production), and editing `community_handle` (`PATCH /api/v1/auth/me`).
- **Live Map & Device Status:** Real-time position of all owner pets, `ECO` vs `LIVE` tracking mode, battery level and `battery_tier`, nearest safe-zone status, and camera follow mode.
- **Safe Zones (Geofences):** Create and edit **circular** safe zones (center + radius), toggle active/paused, delete, and **render** any pre-existing polygon zones (`<Polygon>`) returned by the API (aligned with `#57`, which hides polygon creation in the UI).
- **History & Route Playback:** Query telemetry by time range (`GET /api/v1/devices/:id/history`) and play back routes on the map.
- **Alerts & Native Push:** View geofence and low-battery alerts, acknowledge (`POST /api/v1/devices/:id/alerts/:alert_id/ack`), and receive native push notifications (`#61`).
- **Community Map & Lost Mode:** Query `/api/v1/community/pets` by visible map bounding box, configure `map_visibility` (`private` / `lost_only` / `public`), **Report Lost** (with confirmation and `ttl_hours`), and **Mark as Found**.
- **Collar Management:** Add/remove collars (`hardware_id`), rotate collar tokens (`rotate-token`), and update tracking intervals (`PATCH /api/v1/devices/:id/config`).

---

## 2. Recommended Technical Stack

| Layer | Choice | Rationale |
| :--- | :--- | :--- |
| **Framework** | **React Native (CLI, `ios/` + `android/`)** | Full native control over iOS/Android permissions, deep linking, maps, and push integration inside `/mobile`. |
| **Language** | **TypeScript (`strict: true`)** | Strict typing for `/api/v1` JSON contracts and WebSocket payloads. |
| **Navigation** | **React Navigation v7** | Native stack + bottom tabs with deep linking (`internetofdogs://device/:id`) from push notifications and OAuth callbacks. |
| **Server State & Cache** | **TanStack Query (React Query)** | Caching, retries, and cache invalidation/updates driven by WebSocket events. |
| **Client/UI State** | **Zustand** | Lightweight state for selected pet, map mode (`live` / `history`), follow toggle, and WebSocket connection state. |
| **Maps** | **`react-native-maps`** (Apple Maps on iOS, Google Maps on Android) | Supports `<Circle>`, `<Polygon>` (read-only rendering of existing polygons), `<Polyline>`, custom markers, and `fitToCoordinates`. |
| **Secure Storage** | **`react-native-keychain`** | Stores the `pts_...` Bearer session token in iOS Keychain and Android Keystore. |
| **OAuth & Deep Links** | **`react-native-inappbrowser-reborn`** (ASWebAuthenticationSession / Chrome Custom Tabs) | Secure system-browser OAuth flow with custom scheme callback. |
| **Push Notifications** | **Native FCM/APNs + `expo-notifications` (or Expo Modules)** | Integrates with `POST /api/v1/push/mobile-tokens` (`provider: "expo"`, `ExponentPushToken[...]`) landed in `#61`. |
| **Forms & Validation** | **React Hook Form + Zod** | Mirrors backend bounds (radii, zone names, intervals). |
| **Testing** | **Jest + React Native Testing Library + Maestro (E2E)** | Fast unit/integration tests plus real iOS simulator / Android emulator E2E flows. |

---

## 3. Backend Integration & Remaining Gaps

### 3.1 Authentication (`OAuthController`, `AuthController`, `Auth`)
- **Bearer Tokens Supported:** `InternetOfDogsWeb.Auth` accepts `Authorization: Bearer pts_...` on all protected REST routes and skips browser CSRF `Origin` checks for Bearer-authenticated requests.
- **Demo & Dev Auth Ready:** `POST /api/v1/auth/demo-login` and `POST /api/v1/auth/dev-session` return JSON with the session token for API clients.
- **OAuth mobile callback (closed in M1):** `GET /api/v1/auth/oauth/:provider/start?return_to=mobile` ends at `internetofdogs://auth/callback?code=ptm_...` (or `?auth_error=<code>`) without a cookie, and `POST /api/v1/auth/oauth/mobile-exchange` trades the single-use, 120-second code, with the app's PKCE `code_verifier`, for `{"owner", "session_token"}` (migrations `012` and `018`, details in [oauth-setup.md](oauth-setup.md#the-mobile-app)). Native ID-token verification was not needed.

### 3.2 Real-Time WebSockets (`LiveSocketController`)
- `GET /api/v1/ws` (all owner devices + community events) and `GET /api/v1/devices/:id/ws` accept `Authorization: Bearer pts_...`.
- `require_same_origin` permits native React Native WebSocket handshakes, which send no `Origin` header (checked in M1 against a running API: Bearer without `Origin` is `101` with a `connected` frame, no credentials `401`, a foreign `Origin` `403`).

### 3.3 Native Push Notifications (Landed in `#61`)
- Migration `010_mobile_push_tokens.sql` and `PushController` provide:
  - `GET /api/v1/push/mobile-tokens`
  - `POST /api/v1/push/mobile-tokens` (`platform`: `"ios"` | `"android"`, `provider`: `"expo"`, `token`: `"ExponentPushToken[...]"`, optional `device_label`)
  - `DELETE /api/v1/push/mobile-tokens/:id`
- `DeliveryWorker` delivers alerts via Expo Push API with `data` (`alert_id`, `device_id`, `safe_zone_id`, `alert_type`, `recorded_at`) for deep linking, and sets Android `channelId` to `"geofence_alerts"` or `"battery_alerts"`.
- **Mobile requirement:** The Android app must register notification channels `geofence_alerts` (high importance) and `battery_alerts` on startup, and delete its registered token (`DELETE /api/v1/push/mobile-tokens/:id`) on sign-out.

---

## 4. Proposed `/mobile` Project Structure

```text
mobile/
├── android/                    # Native Android project
├── ios/                        # Native iOS project
├── src/
│   ├── api/
│   │   ├── client.ts           # Fetch wrapper with Bearer auth, ApiError, and 401 handler
│   │   ├── endpoints.ts        # Typed /api/v1/* client
│   │   └── ws.ts               # WebSocket client with exponential backoff & AppState reconnect
│   ├── domain/
│   │   ├── types.ts            # Owner, Device, SafeZone, Alert, TelemetryPoint, CommunityPet
│   │   ├── geo.ts              # Distance calculations, longitude unwrapping, bounds
│   │   └── format.ts           # Relative time, battery, and distance formatting
│   ├── state/
│   │   ├── authStore.ts        # Session state + Keychain persistence
│   │   └── mapStore.ts         # Selected pet, follow mode, history playback state
│   ├── navigation/
│   │   └── RootNavigator.tsx   # Auth stack, Main tabs (Map, Alerts, Community, Settings), Deep links
│   ├── screens/
│   │   ├── auth/               # SignInScreen (Google/Apple/Demo)
│   │   ├── map/                # LiveMapScreen, HistoryPlaybackSheet
│   │   ├── devices/            # DeviceDetailScreen, SafeZonesScreen, CircleZoneEditorScreen, AddDeviceScreen
│   │   ├── alerts/             # AlertsScreen
│   │   ├── community/          # CommunityMapScreen
│   │   └── settings/           # SettingsScreen (profile, community_handle, collars, logout)
│   └── components/
│       ├── map/                # PetMarker, SafeZoneOverlay, CircleZoneEditor, RoutePolyline
│       ├── device/             # PetCard, ModeSwitch (ECO/LIVE), LostPetBanner
│       └── common/             # OfflineBanner, ErrorState, BottomSheet
├── __tests__/                  # Jest unit & integration tests
├── package.json
└── tsconfig.json
```

---

## 5. Milestones & Acceptance Criteria

### M0 — Toolchain, Project Scaffold & API Contracts
- Initialize React Native TypeScript project in `/mobile` (`ios/` + `android/`).
- Configure environment config (`API_BASE_URL`, Google Maps API key).
- Define `src/domain/types.ts`, `src/api/client.ts` (Bearer auth + `401` hook), and `src/api/endpoints.ts` matching `backend/lib/internet_of_dogs/domain/*.ex`.
- **Acceptance criteria:** `tsc --noEmit` and Jest unit tests for API client/domain pass; app builds and boots on iOS Simulator and Android Emulator against `/health`.

### M1 — Authentication, Session Persistence & WebSockets
- Implement backend OAuth mobile token handoff (or native ID-token exchange) so Google/Apple sign-in yields a `pts_...` Bearer token.
- Implement `SignInScreen` (Google, Apple, plus Demo/Dev sign-in when `GET /api/v1/auth/providers` enables them).
- Persist `pts_...` in Keychain/Keystore and restore session via `GET /api/v1/auth/me`.
- Connect `/api/v1/ws` on sign-in with exponential backoff and `AppState` foreground reconnection, updating TanStack Query caches on incoming events.
- **Acceptance criteria:** Sign-in/sign-out persists across app restarts; `401` clears credentials and returns to sign-in; live updates from `simulate_collar.py` appear without manual refresh.

### M2 — Live Map, Pet Inspector & Route History
- Implement `LiveMapScreen` with `react-native-maps`: pet markers (online/offline, low battery, `LIVE`/`ECO`, `LOST`), pet selector sheet, and camera follow mode.
- Implement `DeviceDetailScreen`: `ECO` ↔ `LIVE` toggle, add/delete collar, rotate token.
- Implement `HistoryPlaybackSheet`: time-range query (`GET /api/v1/devices/:id/history`), `<Polyline>` rendering, and play/pause scrubber.
- **Acceptance criteria:** Smooth 60 fps rendering with 500+ history points on both iOS and Android.

### M3 — Circular Safe Zones & Alerts Inbox
- Render all safe zones (`<Circle>` for circles, `<Polygon>` read-only for existing polygons).
- Implement interactive **Circular Safe Zone Editor** (tap/drag center pin, radius slider/input `25 m`–`100 km`, name, pause/resume, delete; `POLYGON_DRAWING_ENABLED = false`).
- Implement `AlertsScreen` with unread indicators and `Acknowledge` (`POST .../ack`).
- **Acceptance criteria:** Creating/editing/pausing/deleting a circular zone triggers real geofence alerts when simulated fixes cross the boundary.

### M4 — Community Map, Lost Mode & Native Push
- Implement `CommunityMapScreen` querying `/api/v1/community/pets` by visible bounding box with `lost_only` filter.
- Add `map_visibility` controls, `community_handle` editing, **Report Lost** (confirmation + TTL), and **Mark as Found**.
- Register Android notification channels (`geofence_alerts`, `battery_alerts`), request push permissions, register token via `POST /api/v1/push/mobile-tokens`, delete on logout, and deep-link notifications to the target pet/alert.
- **Acceptance criteria:** With app backgrounded or terminated, a geofence alert arrives as a native push notification on iOS and Android and opens the corresponding pet on tap.

### M5 — Offline Polish, E2E Suite & Store Readiness
- Offline banner, cached last-known state, and automatic retry on reconnect.
- Maestro E2E suite covering Sign-in → Live Map → Create Circle Zone → Alert + ACK → Report Lost.
- Store configuration: iOS App Store Connect (`NSLocationWhenInUseUsageDescription`, Push Notifications capability) and Android Play Console (restricted Maps API key, `POST_NOTIFICATIONS`, FCM).
