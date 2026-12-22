# Internet of Dogs: mobile app

The React Native app (iOS and Android) for owners. The plan, scope and
milestones are in [`docs/mobile-app-plan.md`](../docs/mobile-app-plan.md).
This is **M0**: the project scaffold, build-time configuration, typed API
contracts and a bootstrap screen that checks the backend's `/health`.

| Path | What |
| --- | --- |
| `src/config.ts` | `API_BASE_URL`, `WS_BASE_URL`, `GOOGLE_MAPS_API_KEY` and their dev defaults |
| `src/domain/types.ts` | JSON contracts mirrored from `backend/lib/internet_of_dogs/domain/*.ex`, the controllers and `events.ex` (WebSocket frames) |
| `src/domain/limits.ts` | Backend validation bounds (config intervals, radii, TTLs, query limits) |
| `src/api/client.ts` | `fetch` wrapper: Bearer token, `ApiError`, `401` hook, timeouts |
| `src/api/endpoints.ts` | Typed `/health` and `/api/v1/*` methods (`api.health()`, `api.createZone()`, ...) |
| `App.tsx` | M0 bootstrap screen |
| `__tests__/` | Jest + React Native Testing Library |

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

Start the backend first (`docker compose up` in `backend/`), then tap
**Check /health** on the bootstrap screen.

## Checks

```sh
npx tsc --noEmit   # strict TypeScript
npm test           # Jest
npm run lint       # ESLint
```
