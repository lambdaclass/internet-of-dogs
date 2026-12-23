# Mobile App Pending Work & Release Checklist (`/mobile`)

This document summarizes everything remaining to take the **Internet of Dogs** React Native mobile app (`/mobile`) from its current TypeScript/Jest-verified state to tested native builds and App Store / Google Play readiness.

For the original architecture and milestones, see [docs/mobile-app-plan.md](mobile-app-plan.md). For day-to-day build and Maestro commands, see [mobile/README.md](../mobile/README.md).

---

## 1. Native Toolchain, Simulators, Physical Devices & E2E Execution (Immediate Blocker)

All JavaScript, TypeScript (`tsc --noEmit`), ESLint, and Jest checks (29 suites, 473 tests) have been verified in `node:22-bookworm` Docker containers, and the iOS/Android JS bundles compile cleanly. However, **no native iOS or Android binary has been compiled or run yet** because the development machine lacks the native React Native toolchains.

### 1.1 macOS Host Toolchain Setup

Install the required native dependencies before building or running `/mobile`:

1. **Node.js (>= 22.11.0), Watchman & CocoaPods (for iOS):**
   ```sh
   brew install node watchman cocoapods
   ```
2. **Xcode (iOS):**
   - Ensure full Xcode is installed (not just Command Line Tools) and an iOS Simulator runtime is downloaded (`Xcode → Settings → Platforms`).
   - Accept license if needed: `sudo xcodebuild -license accept`.
   - Install Ruby/CocoaPods dependencies on first setup:
     ```sh
     cd mobile
     npm install
     cd ios && bundle install && bundle exec pod install && cd ..
     ```
3. **Android Studio & Android SDK (for Android):**
   - Install Android Studio with:
     - Android SDK Platform (matching `compileSdkVersion` / `targetSdkVersion` in `mobile/android/build.gradle`)
     - Android SDK Build-Tools
     - Android SDK Platform-Tools (`adb`)
     - An Android Virtual Device (AVD) image (with Google Play / Google APIs for `react-native-maps`)
   - Ensure `ANDROID_HOME` (`~/Library/Android/sdk`) and `platform-tools` are in `PATH`.
4. **Maestro CLI (for E2E flows):**
   - Requires Java 17+ (`java -version`).
   - Install Maestro CLI per [docs.maestro.dev](https://docs.maestro.dev).

### 1.2 Native Build & Smoke Verification

Run the demo backend first so the app has accounts, pets, and live telemetry:

```sh
cd backend
DEMO_MODE=true DEV_AUTH_ENABLED=true docker compose up --build -d --wait
python3 scripts/simulate_community.py
```

Then start Metro and boot both debug builds:

```sh
cd mobile
npm start
# In separate terminals:
npm run ios
GOOGLE_MAPS_API_KEY="<your-dev-key>" npm run android
```

*(Note: Android requires `GOOGLE_MAPS_API_KEY` at Gradle build time as well as Metro bundle time; without it the Android map stays empty or may fail depending on SDK behavior.)*

**Manual UI & Performance Checks to Perform on Device/Simulator:**
- **Tab bar fit on narrow screens:** Verify all 5 bottom tabs (`Pets`, `Map`, `Alerts`, `Community`, `Settings` at 11 pt labels) render without truncation or wrapping on narrow devices (e.g., iPhone SE / 360 dp Android).
- **Light & dark mode contrast:** Check `PetsScreen`, `LiveMapScreen`, `HistoryPlaybackSheet`, `AlertsScreen`, `CommunityMapScreen`, `DeviceDetailScreen`, and `SettingsScreen` in both OS appearances.
- **Map & 60 fps history playback:** Verify `react-native-maps` gestures (panning disables `followMode`), `PetMarker` rendering, and smooth 60 fps playback with 500+ history fixes (`useTracksViewChanges` and route thinning).
- **OAuth deep-link round-trip:** Test `react-native-inappbrowser-reborn` (`ASWebAuthenticationSession` on iOS, Chrome Custom Tabs on Android) against a backend with Google/Apple OAuth configured (`internetofdogs://auth/callback?code=ptm_...`).
- **Physical device connectivity:** Physical phones cannot reach `localhost` or `10.0.2.2`; set `API_BASE_URL` to the Mac's LAN IP (debug only) or an HTTPS staging URL and restart Metro with `--reset-cache`:
  ```sh
  API_BASE_URL=http://<mac-lan-ip>:8080 npm start -- --reset-cache
  ```

### 1.3 Maestro End-to-End Suite Execution

Five Maestro flows live in `mobile/.maestro/` (`sign_in_demo.yaml`, `pets_home.yaml`, `live_map_and_history.yaml`, `alerts_ack.yaml`, `community_and_lost_mode.yaml`):

```sh
cd mobile
# Android (default APP_ID=com.internetofdogs)
maestro test .maestro

# iOS (until PRODUCT_BUNDLE_IDENTIFIER is changed from template default)
maestro test -e APP_ID=org.reactjs.native.example.InternetOfDogs .maestro
```

> [!WARNING]
> Maestro flows clear app data at startup and, on iOS, clear the simulator's **entire Keychain**. Never run them against a physical personal phone.

---

## 2. Native Push Notifications Activation

The backend (`POST/GET/DELETE /api/v1/push/mobile-tokens`, migration `010_mobile_push_tokens.sql`, `DeliveryWorker` Expo integration) and the mobile app's push architecture (`pushNotifications.ts`, `expoPushAdapter.ts`, Android channels `geofence_alerts` and `battery_alerts`, sign-out cleanup, tap deep-linking) are implemented and unit-tested, **but no build receives push notifications yet** (`unavailablePush` is wired in `mobile/src/services.tsx`).

Pending steps:
1. **Install `expo-notifications`:** React Native `0.89.1` pairs with Expo SDK 59 (`expo@next` pre-release as of December 2026). Once ready:
   - Install `expo` (59) and `expo-notifications` (59) and run `npx install-expo-modules@latest`.
   - Re-run `pod install` on iOS.
2. **Configure Provider Credentials:**
   - **EAS / Expo project:** Configure an EAS project ID for `getExpoPushTokenAsync({ projectId })`.
   - **iOS (APNs):** Enable Push Notifications capability in Apple Developer Portal, generate an APNs key (`.p8`), and upload it to EAS/Expo. Set `aps-environment` to `production` in `InternetOfDogs.entitlements` for App Store/TestFlight builds.
   - **Android (FCM):** Create a Firebase project, download `google-services.json` into `mobile/android/app/`, configure the Google Services Gradle plugin, and upload FCM HTTP v1 credentials to EAS/Expo.
3. **Wire the Adapter:** In `mobile/src/services.tsx`, replace `unavailablePush` with `createExpoPushAdapter(Notifications, { projectId })`.
4. **End-to-End Push Verification:** Test with the app backgrounded and terminated on physical iOS and Android devices (simulators cannot receive APNs pushes reliably).
5. **Known Edge Case (Expired Session Token):** If a session expires without an explicit sign-out, the app cannot call `DELETE /api/v1/push/mobile-tokens/:id`. Because the backend allows the same `ExponentPushToken[...]` under multiple owners, that phone keeps receiving alerts for the previous account until `DeviceNotRegistered` occurs or that account signs out. Consider adding a backend token-reassignment or `device_install_id` uniqueness rule if multi-user shared phones are common.

---

## 3. App Store & Google Play Release Readiness

| Area | iOS Pending | Android Pending |
| :--- | :--- | :--- |
| **App Identifier** | Update `PRODUCT_BUNDLE_IDENTIFIER` (Debug & Release) in Xcode from `org.reactjs.native.example.InternetOfDogs` to your Apple Developer bundle ID (e.g. `com.lambdaclass.internetofdogs`). | `applicationId` is `com.internetofdogs` (cannot be changed after first Google Play upload). |
| **Signing** | Configure Apple Developer Team, Provisioning Profiles, and Distribution Certificate (or Xcode Automatic Signing / Fastlane Match). | Generate a release upload keystore (`release.keystore`) and configure `signingConfigs.release` in `mobile/android/app/build.gradle` (currently uses `debug.keystore`). |
| **Maps API Key** | Uses Apple Maps (no key needed). | Obtain a production `GOOGLE_MAPS_API_KEY`, restrict it to the Android package name + release SHA-1/SHA-256 fingerprints, and inject it at build time. |
| **Production Backend URL** | Set `API_BASE_URL` (HTTPS) for release builds. iOS ATS blocks plain `http://` outside localhost. | Set `API_BASE_URL` (HTTPS) for release builds. |
| **Location Permissions** | `NSLocationWhenInUseUsageDescription` is populated in `Info.plist`, but the app does not request user location yet. Either implement "center map on me" or remove unused location permissions before store review. | `ACCESS_FINE_LOCATION` and `ACCESS_COARSE_LOCATION` are declared in `AndroidManifest.xml`; remove before Play Store submission if "center map on me" is not yet implemented. |
| **Store Assets** | App Store screenshots, privacy policy URL, App Privacy nutrition labels (location, user ID, push token). | Play Store feature graphic, screenshots, Data Safety form, privacy policy URL. |

---

## 4. Deferred Features & UX Polish

- **Safe Zones UI (Circles & Polygons):** Intentionally excluded from `/mobile` (and hidden in the web UI via `#57` and `#78`) while product focus is elsewhere. Existing zones remain monitored on the backend and trigger alerts.
- **Persistent Offline Cache:** TanStack Query cache is currently in-memory only. Opening the app cold without connectivity keeps the user signed in (`Keychain`/`Keystore`), but shows empty/error states until connectivity returns. Adding a `PersistQueryClientProvider` (e.g. MMKV or AsyncStorage) would enable offline viewing of last-known pet positions.
- **Tab Bar Vector Icons:** Bottom tabs currently use text-only labels. Adding an icon library (e.g., `react-native-vector-icons` or custom SVG icons via `react-native-svg`) will improve ergonomics on narrow phones.
- **Quick "Mark as Found" on Pet Cards:** Currently lives in `DeviceDetailScreen`; on the web dashboard it also appears directly on the lost pet card.
- **In-App eSIM Purchase & Provisioning (README Priority #6):** Purchasing an eSIM data plan and assigning it to a collar device directly from the mobile app is not yet designed or scoped.

---

## 5. Suggested Execution Order

1. **Install local toolchain** (`node`, `watchman`, `cocoapods`, Xcode Simulator, Android Studio/SDK, Maestro) and boot both debug builds.
2. **Run Maestro E2E flows** against `backend/docker-compose.yml` + `simulate_community.py` and fix any layout/navigation/testID issues found on real viewports.
3. **Activate `expo-notifications`** with real APNs & FCM credentials and verify background/terminated push delivery on physical devices.
4. **Harden release config** (iOS Bundle ID, Android release keystore, restricted Google Maps key, HTTPS staging/prod URL, permission audit) and distribute internal previews via TestFlight / Google Play Internal Testing.
