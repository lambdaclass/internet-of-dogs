/**
 * What the `expo` package, which `expo-notifications` loads, expects to find
 * in `process.env`. The Expo CLI would write these values into the bundle;
 * this app is bundled by the React Native CLI, so they are set as it starts:
 * `index.js` imports this file before anything else.
 */

import { Platform } from 'react-native';

// Under Metro an object that exists at runtime, unlike the variables of
// `./config.ts`, which Babel replaces.
declare const process: { readonly env: Record<string, string | undefined> };

// Without it every start of a debug build shows a warning over the tab bar.
process.env.EXPO_OS = Platform.OS;

// `expo` would replace the global `fetch`, which every request to the backend
// uses (`./api/client.ts`), with its own. This keeps React Native's.
process.env.EXPO_PUBLIC_USE_RN_FETCH = '1';
