# Internet of Dogs: mobile app

The React Native app (iOS and Android) for owners. The plan, scope and
milestones are in [`docs/mobile-app-plan.md`](../docs/mobile-app-plan.md).
On top of sign-in and the live WebSocket (M1) and the live map, route history
and collar management (M2), it has the **M3 and M4** features except safe
zones: the alerts inbox, the community map, lost reports and sharing
controls, and push notifications, which still need their credentials (see
[Push notifications](#push-notifications)). Creating and editing safe zones
is not in the app yet. **M5** adds [offline support](#offline), the
[Maestro end-to-end flows](#end-to-end-tests-maestro) and the native
configuration for the [stores](#store-release).

| Path | What |
| --- | --- |
| `src/config.ts` | `API_BASE_URL`, `WS_BASE_URL`, `GOOGLE_MAPS_API_KEY`, `EXPO_PROJECT_ID` and their dev defaults |
| `src/expoRuntime.ts` | What the `expo` package needs to know without the Expo CLI; `index.js` loads it first |
| `src/domain/types.ts` | JSON contracts mirrored from `backend/lib/internet_of_dogs/domain/*.ex`, the controllers and `events.ex` (WebSocket frames) |
| `src/domain/format.ts` | Ages, distances, speeds, battery; when a collar counts as online, low on battery or lost |
| `src/domain/geo.ts` | Distances, map regions and the bounding boxes they cover, grouping close pins, route statistics, and thinning a route before it is drawn |
| `src/domain/pets.ts` | The order of the pets; the cooldown of a ring request |
| `src/domain/alerts.ts`, `src/domain/community.ts` | Alert names and order; which community pets and reports belong in a list |
| `src/domain/intervals.ts` | The reporting intervals as a person edits them: from text to a valid patch |
| `src/domain/limits.ts` | Backend validation bounds (config intervals, radii, TTLs, query limits) |
| `src/api/client.ts` | `fetch` wrapper: Bearer token, `ApiError`, `401` and network failure hooks, timeouts |
| `src/api/endpoints.ts` | Typed `/health` and `/api/v1/*` methods (`api.health()`, `api.createZone()`, ...) |
| `src/api/oauth.ts` | Mobile OAuth start URL, its PKCE verifier and challenge, and `internetofdogs://auth/callback` parsing |
| `src/api/sessionStorage.ts` | The `pts_...` session token, and the id of the registered push token, in the Keychain / Keystore (`react-native-keychain`) |
| `src/api/pushNotifications.ts`, `src/api/expoPushAdapter.ts` | Push permission, Android channels, token registration and taps, behind a `PushAdapter`; the adapter for `expo-notifications` |
| `src/api/ws.ts` | `LiveSocketClient`: `/api/v1/ws` with the Bearer token, backoff from 1 s to 30 s, heartbeat, reconnect on foreground or once the network is back |
| `src/api/location.ts` | Where the phone is, for **Center on me**, behind a `LocationAdapter` (`@react-native-community/geolocation`): permission on each system, then the position |
| `src/api/photoPicker.ts` | Photos for a report, from the library or the camera, behind a `PhotoPickerAdapter` (`react-native-image-picker`): resized, and checked against the backend's types and size |
| `src/api/connectivity.ts` | Whether the server can be reached (NetInfo and `GET /health`), for TanStack Query's `onlineManager` |
| `src/api/wsCacheSync.ts`, `src/api/queryKeys.ts` | WebSocket events applied to the TanStack Query cache |
| `src/api/queries.ts`, `src/hooks/` | Queries shared by several components, and the hooks that read them |
| `src/state/authStore.ts` | Zustand session store: restore, sign-in (OAuth, demo, dev), sign-out, `401` handling |
| `src/state/mapStore.ts` | Zustand map store: selected pet, follow mode, live or history, playback |
| `src/state/queryClient.ts` | TanStack Query defaults (retries only for connectivity and `5xx`) |
| `src/state/queryPersister.ts` | The part of the query cache that is saved on the phone (AsyncStorage), see [Offline](#offline) |
| `src/services.tsx` | The app's singletons (API client, stores, socket) and their React context |
| `src/navigation/` | `RootNavigator`: the Pets (first), Map, Alerts, Community and Settings tabs, with the collar screens stacked over them; `navigationRef`, for showing a pet on the map from any screen or a tapped notification |
| `src/screens/` | `auth/SignInScreen`, `pets/PetsScreen`, `map/LiveMapScreen`, `map/HistoryPlaybackSheet`, `alerts/AlertsScreen`, `community/CommunityMapScreen`, `community/ReportDogScreen`, `device/DeviceDetailScreen`, `device/AddDeviceScreen`, `settings/SettingsScreen` |
| `src/components/` | Map markers, buttons and route line, pet tile and card, favorite, ring and lost buttons, lost report, interval and sharing controls, the card of a community report, one-time token, `common/OfflineBanner` and `common/ErrorState` |
| `src/ui/` | Theme (light/dark), `Button`, `SegmentedControl`, `TabIcon` (the tab bar's vector icons) |
| `App.tsx` | Providers and the session gate (splash, sign-in or `RootNavigator`) |
| `__tests__/`, `test-utils/` | Jest + React Native Testing Library, with fake `fetch`, network, location, photos, clipboard, WebSocket, AppState, browser, push notifications, token and cache storage |
| `.maestro/` | End-to-end flows for a simulator or emulator |

### Sign-in with Google and Apple

The app opens `GET /api/v1/auth/oauth/<provider>/start?return_to=mobile` in
the system browser (`react-native-inappbrowser-reborn`:
ASWebAuthenticationSession on iOS, a Custom Tab on Android). The backend
ends the sign-in at `internetofdogs://auth/callback?code=ptm_...`, and the
app exchanges the single-use code at
`POST /api/v1/auth/oauth/mobile-exchange` for the session token. Android
declares the scheme with an intent filter on `MainActivity`; iOS needs no
URL type, since the authentication session catches the redirect itself. The
providers' setup is unchanged (see
[`docs/oauth-setup.md`](../docs/oauth-setup.md#the-mobile-app)); a backend
with only demo or development sign-in works too.

On Android any app can declare the `internetofdogs` scheme and receive the
redirect, so the code alone does not sign anybody in (PKCE, RFC 7636). Every
sign-in makes a random 32-byte `code_verifier`, starts with its S256
`code_challenge` in the URL, and sends the verifier only with the code. The
verifier stays in memory: when the system kills the app while the browser is
open, the person signs in again. The random bytes come from the phone's secure
generator through `react-native-get-random-values` (Hermes has no
`crypto.getRandomValues`), a native module: run `pod install` and rebuild the
app after pulling it. SHA-256 is `@noble/hashes`, which is plain JavaScript.

### Pets

The first screen follows "My Pets" on the web dashboard: a card per pet, the
favorites above the others and the newest first in each section. A
notification that launches the app opens the map instead.

- **Favorites** (`PATCH /api/v1/devices/:id/favorite`) move at once, on every
  screen, and go back with an explanation if the server refuses. The map and
  the alerts list the pets newest first, whether they are favorites or not.
- **Ring** (`POST /api/v1/devices/:id/ring`) only records a request: **collars
  do not play a sound yet**, so the app says "Queued", never "Ringing". The
  button then counts down the server's 15 s cooldown; after a `429` it waits
  as long as `Retry-After` says.
- **Report lost** and **Mark as found** are on each pet's card here and on the
  selected pet's card on the map. Reporting asks first and lasts 24 hours; the
  pet's details offer other durations. All three share `useLostPet`, so a
  change on its way disables the button everywhere.
- **View Map** shows how many pets are lost or, when none is, online.

### Map and history

- **Maps**: Apple Maps on iOS, Google Maps on Android, which needs
  `GOOGLE_MAPS_API_KEY` (below).
- **Center on me**, here and on the community map, moves the camera to the
  person and stops following the pet. Only pressing it asks for the location
  permission, and a dialog says so when it is denied or the phone does not
  know where it is. An approximate location (Android 12, iOS 14) is enough.
  From then on both maps also show the person's position, until they sign out
  or restart the app.
- **Online**: a collar is online while its last fix is at most
  `max(2 × its reporting interval, 10 min)` old, the backend's own rule
  (`Domain.Admin.operational_status/3`), so an `eco` collar or a sleeping pet
  is not shown as offline while it works as configured.
- **History**: a range loads at most 5000 fixes, as many as the API gives, and
  it answers the oldest of the range first. When a range has more, the sheet says that the
  latest ones are missing.
- **Performance**: a route is thinned to at most 500 vertices (keeping its
  corners) and sent to the native map once; a playback step only moves the
  position marker. Statistics and playback use every fix.
- **Reporting intervals** are edited in the pet's details, within the backend's
  limits (`Domain.DeviceConfig`), which are checked before anything is sent.
  Only the fields that changed are sent, and the ones that are not being edited
  follow changes made elsewhere.
- **Collar tokens** (`ptk_...`) are shown once and kept only in the screen's
  state, never in the query cache. **Copy token** puts one on the phone's
  clipboard, which other apps can read and iOS may share with the person's other
  devices; nothing else copies it.

### Alerts

The inbox merges the latest 50 alerts of every pet, newest first. The number
on the Alerts tab counts the ones among them that are not acknowledged.
Pressing an alert shows its pet on the live map.

### Community map

- It asks for the pets in the visible area 400 ms after the map stops moving,
  at most 200 per request, and says when an area has more.
- The API requires `min_lng <= max_lng`, so an area that crosses the
  antimeridian is asked for in two requests, and their pets are merged.
- Live events add, move and remove pets in the areas already loaded, without
  another request.
- **Reports** (`/api/v1/community/reports`) are dogs that somebody lost
  (orange) or found (blue), in square pins where they said it was. They are
  asked for like the pets, with the same areas. The account's own WebSocket says
  nothing about them: a second one to their public feed
  (`/api/v1/community/ws`) keeps them current while the map is on screen.
- Pressing one shows its details. The list has no contact details, so the card
  asks for the report on its own (`GET .../reports/:id`), which also has its
  comments and sightings and says whether it is one's own: then it can be
  **marked as reunited**, after a confirmation, since that cannot be undone.
- **Edit**, on one's own reports, opens the form of a new report with what this
  one says, and sends only what changed (`PATCH .../reports/:id`). The API
  changes neither the kind of report nor its photos. An edit keeps the report on
  the map for another 30 days and brings back one that expired; one marked as
  reunited is over.
- **Comment** adds a comment or, with **I saw it**, a sighting: where (a tap on
  the map), how long ago, and what the dog was doing. The server requires the
  place and the text. The name is optional: without one it is signed with the
  owner's community handle, or `Member`. The report shows it at once.
- **Same dog**, in the same form, links the report with one of the other kind
  (a lost dog with a found one). It offers the active ones, the nearest first,
  wherever they are: not only those on the map, which `Lost only` or the
  keyboard may leave out. The API answers with the latest ones, so those within
  about 55 km of the report are asked for as well. Both reports show the link,
  and pressing it opens the other one and takes the map there, even if that one
  is over by now.
- **Flag**, on other people's active reports, asks the platform admins to look
  at one, after a confirmation. The API takes no reason, and does not say that
  somebody had flagged it already: it answers the same and counts one flag a
  day per account.
- **Zoomed out** (more than 0.2° of latitude, about 22 km), pets and reports
  close to each other share a pin with their number, red when any of them is
  lost. Pressing it zooms in to them. The groups are the cells of a grid fixed to
  the world, so they stay the same while the map moves; closer than that, every
  pin is shown. The report whose card is open always keeps its own.
- **Center on me** (see [Map and history](#map-and-history)) also loads what is
  around the person: the server is asked for that area, like for any other.
- **Report dog** opens a form with a map to pick the place, at first the center
  of the community map. Reports are public: anyone can see them, even without
  an account, for 30 days or until the dog is marked as reunited.
- **Photos** of a new report, up to three, are chosen from the phone or taken
  with its camera (`react-native-image-picker`). They are resized to at most
  900 pixels and encoded again as JPEG (a PNG stays one), which leaves the
  place where they were taken behind; the server accepts up to 2 MiB each.
- On Android the library keeps the camera's orientation as metadata instead of
  turning the pixels, and the server drops all metadata. A native module of the
  app (`PhotoOrientation*.kt`) turns them first; if it cannot, the photo is sent
  as it is.
- Apple's map ignores the `anchor` of a pin and puts the middle of its view on
  the place, so there the pins have a fixed height and a `centerOffset`
  (`src/components/map/LabeledPin.tsx`).
- The dashed outline of an approximate position is drawn on iOS only: Google
  Maps on Android shows the same circle with a solid one.

### Push notifications

`expo` 59 and `expo-notifications` 59 are installed and wired
(`src/services.tsx`, `src/api/expoPushAdapter.ts`). **They are on in builds
with an `EXPO_PROJECT_ID`** (see [Configuration](#configuration)). Without one
the app uses `unavailablePush`: it asks for nothing, registers nothing, and
Settings says that push notifications are not available.

No credentials are in the repository. What is still needed:

1. **`EXPO_PROJECT_ID`**: create an EAS project on
   [expo.dev](https://expo.dev) and set its ID, a UUID, when bundling the app.
   (`eas init` would write it into `app.json`, which the app does not read.)
2. **iOS**: turn on Push Notifications for the App ID, create an APNs key
   (`.p8`) and upload it to the EAS project's credentials. The app has the
   entitlement already, but only a signed build carries it.
3. **Android**: create a Firebase project with the package `com.internetofdogs`,
   put its `google-services.json` in `android/app/`, and upload an FCM v1
   service account key to the EAS project's credentials. Gradle applies the Google Services
   plugin only when that file exists, so builds work without it; the app then
   says in Settings that it could not turn the notifications on.

`google-services.json` and `*.p8` are in `.gitignore`: hand them to the build
some other way.

What then happens: after signing in, the app creates the Android channels
`geofence_alerts` and `battery_alerts`, asks for permission once, and
registers its token (`POST /api/v1/push/mobile-tokens`) on every start.
Signing out deletes the token first, while the session is still valid. A
session that expires cannot delete it, so that phone keeps getting the
account's alerts until somebody signs in on it: a token belongs to one account,
and registering it moves it to the one that is signed in now.
Tapping a notification opens the pet on the map. One that arrives while the
app is open is shown too, with a banner and a sound: the default of
`expo-notifications`, so the app sets no handler of its own.

**Only the native modules of Expo are used, not its CLI**: Metro, Babel and the
release bundles are still those of the React Native CLI (`npm start`,
`npm run ios`). `install-expo-modules` would switch them, so do not run it
again without reading what it changes. The `expo` package also replaces the
global `fetch` when it loads; `src/expoRuntime.ts` keeps React Native's.

### Offline

- **Offline means that the server does not answer** `GET /health`, whatever
  the phone thinks of its network: a backend on the local network works
  without internet. The app looks when the network changes, when a request
  gets no answer, when the live socket drops and when it returns to the
  foreground; while offline it asks again every 10 s. It does not poll while
  online, and NetInfo's own check, which asks a Google server, is turned off.
- **Reading**: a banner over the signed-in app says that the data shown is the
  last loaded. Queries pause, and a screen that has nothing to show says so
  (`ErrorState`). Back online, they go on, stale data is fetched again and the
  live socket reconnects at once.
- **Changes** (acknowledging, reporting lost, deleting, ...) fail at once
  instead of waiting for a connection, so nothing is sent when nobody expects
  it any more.
- **Started without a connection**, the app stays signed in and shows the last
  known pets. The device list, the latest fix of each pet and its alerts are
  saved on the phone (AsyncStorage) about a second after they change, and
  restored on start, before the session. Routes, the community map and the
  account itself still need a connection.
- What was saved more than 24 hours ago, or by a version of the app with another
  `QUERY_CACHE_VERSION`, is discarded. Raise that number
  (`src/state/queryPersister.ts`) when `Device`, `TelemetryPoint` or `Alert`
  change shape.
- **What is saved** has no session or collar tokens, no errors and no unsent
  changes. It is not encrypted beyond what the system does for every app, and it
  is left out of backups. Signing out, an expired session and a start without a
  session erase it, so the next owner of the phone never sees it.

## Requirements

Node.js 22.11 or newer. Running on a simulator also needs the usual React
Native toolchains ([Set Up Your Environment](https://reactnative.dev/docs/set-up-your-environment)):
Xcode and CocoaPods for iOS, Android Studio (SDK, emulator, JDK) for
Android. The app runs on iOS 16.4 (what Expo 59 needs) and Android 7.0 or
newer.

Without Node on the host, the JavaScript checks run in Docker:

```sh
docker run --rm -v "$PWD/..":/repo -w /repo/mobile node:22-bookworm-slim \
  sh -c 'npm ci && npx tsc --noEmit && npm test && npm run lint'
```

## Configuration

Set at bundle time (Metro reads the environment and Babel inlines only these
four names, see `babel.config.js`):

| Variable | Default | Notes |
| --- | --- | --- |
| `API_BASE_URL` | iOS Simulator: `http://localhost:8080`; Android Emulator: `http://10.0.2.2:8080` | The backend from `backend/docker-compose.yml` on this machine. A physical device needs the machine's LAN address or an HTTPS URL. |
| `WS_BASE_URL` | `API_BASE_URL` with `http` → `ws`, `https` → `wss` | Only needed when the WebSockets live elsewhere. |
| `GOOGLE_MAPS_API_KEY` | unset | Needed for the map on Android, where Gradle also writes it into the manifest: set it for the Android build (`npm run android`) as well as for Metro. Without it the Android map stays empty. It ends up in the app like every client key, so restrict it to the app's package and signing certificate. |
| `EXPO_PROJECT_ID` | unset | The UUID of the EAS project with the push credentials. Without it the app has no push notifications; anything but a UUID stops the app at startup. Not a secret. |

Metro caches transformed files, so restart it with `--reset-cache` after
changing a variable:

```sh
API_BASE_URL=https://api.example.com npm start -- --reset-cache
```

Release builds have no special default yet: set `API_BASE_URL` for them.

## Running

```sh
npm install
cd ios && bundle install && bundle exec pod install && cd ..   # iOS, first time and after a native library changes
npm start                                                     # Metro
npm run ios                                                   # or: npm run android
```

Start the backend first (`docker compose up` in `backend/`). Locally, without
Google or Apple configured, start it with `DEMO_MODE=true` (demo accounts)
or `DEV_AUTH_ENABLED=true` (sign in with any email) to have something to sign
in with.

## Checks

```sh
npx tsc --noEmit   # strict TypeScript
npm test           # Jest
npm run lint       # ESLint
```

## End-to-end tests (Maestro)

The flows in `.maestro/` drive the real app on an iOS Simulator or Android
Emulator against the demo backend. They need the
[Maestro CLI](https://docs.maestro.dev) (and Java 17 or newer).

| Flow | What |
| --- | --- |
| `sign_in_demo.yaml` | Signs in from a clean start with a demo account; the other flows begin with it |
| `pets_home.yaml` | Marks Sofía's Luna as a favorite, rings its collar, and goes to its map and history from its details |
| `live_map_and_history.yaml` | Picks a pet, replays its route, changes speed and range |
| `alerts_ack.yaml` | Waits for an alert of Valentina's Coco and acknowledges it |
| `community_and_lost_mode.yaml` | Community map and its filter; reports Sofía's Luna lost, then found |

1. Start the backend in demo mode, and keep the simulator of the
   [community map demo](../backend/README.md#community-map-demo) running: it
   creates the accounts and pets, and makes Coco leave its safe zone about
   once a minute.

   ```sh
   cd backend
   DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
   python3 scripts/simulate_community.py
   ```

2. In `mobile/`, install the debug build (release builds refuse plain HTTP)
   with Metro running: `npm start`, then `npm run android` or `npm run ios`.
3. Run every flow, or one:

   ```sh
   maestro test .maestro                                                    # Android
   maestro test -e APP_ID=org.reactjs.native.example.InternetOfDogs .maestro # iOS
   maestro test .maestro/alerts_ack.yaml
   ```

`APP_ID` defaults to Android's `com.internetofdogs`. Every flow starts by
clearing the app's data and, on iOS, the simulator's **whole** Keychain, so do
not run them on your own phone. They find elements by `testID`;
`__tests__/maestroFlows.test.js` fails when one they use no longer exists.

## Store release

The display name, permissions, push entitlement and Maps key are configured.
What a release still needs:

| | iOS | Android |
| --- | --- | --- |
| **App ID** | Still the template's `org.reactjs.native.example.InternetOfDogs`: set `PRODUCT_BUNDLE_IDENTIFIER` (Debug and Release) to an identifier registered in the Apple Developer account | `applicationId` is `com.internetofdogs`; it cannot change after the first upload |
| **Signing** | A development team (paid membership: a free one cannot sign the push entitlement) and a distribution profile | `release` is signed with the public `debug.keystore`: create an upload key, keep it and its passwords out of the repository, and use Play App Signing |
| **Push** (and `EXPO_PROJECT_ID`) | Turn on Push Notifications for the App ID and create an APNs key (`.p8`) | A Firebase project with this package name: `google-services.json` and an FCM v1 service account key |
| **Maps** | Apple Maps, no key | A key for Maps SDK for Android, see below |
| **Version** | `MARKETING_VERSION`, `CURRENT_PROJECT_VERSION` | `versionName`, `versionCode` (higher for every upload) |

- **Server**: build with an `https://` `API_BASE_URL`: the default is only
  reachable from a simulator, and release builds refuse plain HTTP.
- **Google Maps key**: restrict it to *Android apps* with the package name and
  the SHA-1 of every certificate that signs the app (debug, upload and, for
  installs from Google Play, the Play App Signing one), and to the *Maps SDK
  for Android* API. Gradle reads `GOOGLE_MAPS_API_KEY` from the environment or
  from a Gradle property, for example in `~/.gradle/gradle.properties`.
- **Push entitlement**: `InternetOfDogs.entitlements` says
  `aps-environment: development`. Xcode replaces it with `production` when it
  exports for TestFlight or the App Store. The APNs and FCM keys go to the EAS
  project (see [Push notifications](#push-notifications)).
- **Location**: both stores ask what the permissions are for (iOS
  `NSLocationWhenInUseUsageDescription`; Android coarse and fine). It is to
  center a map on the person when they press **Center on me**, only while the app
  is in use. The app never sends or saves the position itself, but the community
  map then asks the server for the pets in the area around it.
- **Photos and camera**: iOS asks for the camera when **Take photo** is first
  pressed (`NSCameraUsageDescription`); choosing photos uses the system's
  picker, which needs no permission (`NSPhotoLibraryUsageDescription` is there
  because the library links the Photos framework). Android needs neither: do
  not add `CAMERA` to its manifest, or the camera app cannot be opened without
  asking for it. The photos of a report are public.
