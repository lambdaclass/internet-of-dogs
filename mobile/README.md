# Internet of Dogs: mobile app

The React Native app (iOS and Android) for owners. The plan, scope and
milestones are in [`docs/mobile-app-plan.md`](../docs/mobile-app-plan.md).
This is **M1**: on top of the M0 scaffold (build-time configuration, typed
API contracts), sign-in with Google, Apple, demo accounts and development
sessions, a session kept in the Keychain / Keystore across restarts, and an
overview of the account's devices kept current by the live WebSocket.

| Path | What |
| --- | --- |
| `src/config.ts` | `API_BASE_URL`, `WS_BASE_URL`, `GOOGLE_MAPS_API_KEY` and their dev defaults |
| `src/domain/types.ts` | JSON contracts mirrored from `backend/lib/internet_of_dogs/domain/*.ex`, the controllers and `events.ex` (WebSocket frames) |
| `src/domain/limits.ts` | Backend validation bounds (config intervals, radii, TTLs, query limits) |
| `src/api/client.ts` | `fetch` wrapper: Bearer token, `ApiError`, `401` hook, timeouts |
| `src/api/endpoints.ts` | Typed `/health` and `/api/v1/*` methods (`api.health()`, `api.createZone()`, ...) |
| `src/api/oauth.ts` | Mobile OAuth start URL and `internetofdogs://auth/callback` parsing |
| `src/api/sessionStorage.ts` | The `pts_...` session token in the Keychain / Keystore (`react-native-keychain`) |
| `src/api/ws.ts` | `LiveSocketClient`: `/api/v1/ws` with the Bearer token, backoff from 1 s to 30 s, heartbeat, reconnect on foreground |
| `src/api/wsCacheSync.ts`, `src/api/queryKeys.ts` | WebSocket events applied to the TanStack Query cache |
| `src/state/authStore.ts` | Zustand session store: restore, sign-in (OAuth, demo, dev), sign-out, `401` handling |
| `src/state/queryClient.ts` | TanStack Query defaults (retries only for connectivity and `5xx`) |
| `src/services.tsx` | The app's singletons (API client, stores, socket) and their React context |
| `src/screens/` | `auth/SignInScreen.tsx`, `home/HomeScreen.tsx` |
| `src/ui/` | Theme (light/dark) and `Button` |
| `App.tsx` | Providers and the session gate (splash, sign-in or overview) |
| `__tests__/`, `test-utils/` | Jest + React Native Testing Library, with fake `fetch`, WebSocket, AppState, browser and token storage |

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

## Requirements

Node.js 22.11 or newer. Running on a simulator also needs the usual React
Native toolchains ([Set Up Your Environment](https://reactnative.dev/docs/set-up-your-environment)):
Xcode and CocoaPods for iOS, Android Studio (SDK, emulator, JDK) for
Android.

Without Node on the host, the JavaScript checks run in Docker:

```sh
docker run --rm -v "$PWD/..":/repo -w /repo/mobile node:22-bookworm-slim \
  sh -c 'npm ci && npx tsc --noEmit && npm test && npm run lint'
```

## Configuration

Set at bundle time (Metro reads the environment and Babel inlines only these
three names, see `babel.config.js`):

| Variable | Default | Notes |
| --- | --- | --- |
| `API_BASE_URL` | iOS Simulator: `http://localhost:8080`; Android Emulator: `http://10.0.2.2:8080` | The backend from `backend/docker-compose.yml` on this machine. A physical device needs the machine's LAN address or an HTTPS URL. |
| `WS_BASE_URL` | `API_BASE_URL` with `http` → `ws`, `https` → `wss` | Only needed when the WebSockets live elsewhere. |
| `GOOGLE_MAPS_API_KEY` | unset | Optional until the maps land (M2). It ends up in the app bundle like every client key, so restrict it to the app's package and signing certificate. |

Metro caches transformed files, so restart it with `--reset-cache` after
changing a variable:

```sh
API_BASE_URL=https://api.example.com npm start -- --reset-cache
```

Release builds have no special default yet: set `API_BASE_URL` for them.

## Running

```sh
npm install
cd ios && bundle install && bundle exec pod install && cd ..   # iOS, first time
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
