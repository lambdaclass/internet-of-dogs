/* global jest, globalThis */
// Native safe-area insets are not available under Jest; use the library's mock
// (fixed insets, children rendered immediately).
jest.mock(
  'react-native-safe-area-context',
  () => require('react-native-safe-area-context/jest/mock').default,
);

// The Keychain / Keystore native module does not exist under Jest: an
// in-memory store per service, with the library's result shapes.
// `__resetMockKeychain()` empties it.
jest.mock('react-native-keychain', () => {
  const entries = new Map();
  const serviceOf = options => (options && options.service) || 'default';
  return {
    __esModule: true,
    ACCESSIBLE: {
      WHEN_UNLOCKED: 'AccessibleWhenUnlocked',
      AFTER_FIRST_UNLOCK: 'AccessibleAfterFirstUnlock',
      WHEN_PASSCODE_SET_THIS_DEVICE_ONLY:
        'AccessibleWhenPasscodeSetThisDeviceOnly',
      WHEN_UNLOCKED_THIS_DEVICE_ONLY: 'AccessibleWhenUnlockedThisDeviceOnly',
      AFTER_FIRST_UNLOCK_THIS_DEVICE_ONLY:
        'AccessibleAfterFirstUnlockThisDeviceOnly',
    },
    setGenericPassword: jest.fn(async (username, password, options) => {
      const service = serviceOf(options);
      entries.set(service, { username, password, service, options });
      return { service, storage: 'keychain' };
    }),
    getGenericPassword: jest.fn(async options => {
      const entry = entries.get(serviceOf(options));
      return entry
        ? {
            username: entry.username,
            password: entry.password,
            service: entry.service,
            storage: 'keychain',
          }
        : false;
    }),
    resetGenericPassword: jest.fn(async options =>
      entries.delete(serviceOf(options)),
    ),
    __resetMockKeychain: () => entries.clear(),
  };
});

// The phone's secure random generator does not exist under Jest. The library
// only adds `crypto.getRandomValues` where it is missing, and Node.js has it.
jest.mock('react-native-get-random-values', () => ({}));

// The system-browser sign-in (ASWebAuthenticationSession / Custom Tabs):
// available, and closed by the user unless a test scripts `openAuth`.
jest.mock('react-native-inappbrowser-reborn', () => {
  const InAppBrowser = {
    isAvailable: jest.fn(() => Promise.resolve(true)),
    openAuth: jest.fn(() => Promise.resolve({ type: 'cancel' })),
    closeAuth: jest.fn(),
    open: jest.fn(() => Promise.resolve({ type: 'cancel' })),
    close: jest.fn(),
    warmup: jest.fn(() => Promise.resolve(true)),
    mayLaunchUrl: jest.fn(),
  };
  return { __esModule: true, default: InAppBrowser, InAppBrowser };
});

// The phone's storage, in memory (the library's own mock). `createTestServices`
// passes a storage of its own to each test instead.
jest.mock('@react-native-async-storage/async-storage', () =>
  require('@react-native-async-storage/async-storage/jest'),
);

// The phone's location: allowed, in Buenos Aires.
jest.mock('@react-native-community/geolocation', () => ({
  __esModule: true,
  default: {
    setRNConfiguration: jest.fn(),
    requestAuthorization: jest.fn(success => success()),
    getCurrentPosition: jest.fn(success =>
      success({
        coords: { latitude: -34.6083, longitude: -58.3712, accuracy: 10 },
        timestamp: Date.now(),
      }),
    ),
  },
}));

// The phone's clipboard (the library's own mock): `setString` is a spy.
jest.mock('@react-native-clipboard/clipboard', () =>
  require('@react-native-clipboard/clipboard/jest/clipboard-mock.js'),
);

// The phone's photos and camera (`src/api/photoPicker.ts`): closed by the
// person without choosing any, unless a test answers for them.
jest.mock('react-native-image-picker', () => ({
  __esModule: true,
  launchCamera: jest.fn(async () => ({ didCancel: true })),
  launchImageLibrary: jest.fn(async () => ({ didCancel: true })),
}));

// The phone's notifications: nobody was asked for the permission yet, and who
// is asked allows them. Only what `src/api/expoPushAdapter.ts` uses.
jest.mock('expo-notifications', () => {
  const permission = status => ({
    status,
    granted: status === 'granted',
    canAskAgain: true,
    expires: 'never',
  });
  return {
    __esModule: true,
    setNotificationChannelAsync: jest.fn(async () => null),
    getPermissionsAsync: jest.fn(async () => permission('undetermined')),
    requestPermissionsAsync: jest.fn(async () => permission('granted')),
    getExpoPushTokenAsync: jest.fn(async () => ({
      type: 'expo',
      data: 'ExponentPushToken[jest]',
    })),
    getLastNotificationResponse: jest.fn(() => null),
    clearLastNotificationResponse: jest.fn(),
    addNotificationResponseReceivedListener: jest.fn(() => ({
      remove: jest.fn(),
    })),
  };
});

// Vector drawings: plain views with the props they were given.
jest.mock('react-native-svg', () => {
  const { createElement } = require('react');
  const { View } = require('react-native');
  const shape = name => {
    const Component = props => createElement(View, props);
    Component.displayName = name;
    return Component;
  };
  const Svg = shape('Svg');
  return {
    __esModule: true,
    default: Svg,
    Svg,
    G: shape('G'),
    Path: shape('Path'),
    Ellipse: shape('Ellipse'),
  };
});

// The phone's network (`src/api/connectivity.ts`): connected, without changes.
jest.mock('@react-native-community/netinfo', () =>
  require('@react-native-community/netinfo/jest/netinfo-mock.js'),
);

// The native map does not exist under Jest. Every component renders a plain
// `View` with the props it was given, so tests can read a marker's coordinate
// and fire map events; the camera methods are spies shared by every map
// (`jest.requireMock('react-native-maps').__camera`).
jest.mock('react-native-maps', () => {
  const { createElement, useEffect, useImperativeHandle } = require('react');
  const { View } = require('react-native');
  const camera = {
    animateCamera: jest.fn(),
    animateToRegion: jest.fn(),
    fitToCoordinates: jest.fn(),
  };
  const passthrough = name => {
    const Component = props => createElement(View, props);
    Component.displayName = name;
    return Component;
  };
  const MapView = ({ ref, onMapReady, ...props }) => {
    useImperativeHandle(ref, () => camera, []);
    useEffect(() => {
      onMapReady?.();
      // Once, like the native event.
      // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);
    return createElement(View, props);
  };
  return {
    __esModule: true,
    default: MapView,
    MapView,
    Marker: passthrough('Marker'),
    Polyline: passthrough('Polyline'),
    Circle: passthrough('Circle'),
    Polygon: passthrough('Polygon'),
    Callout: passthrough('Callout'),
    PROVIDER_DEFAULT: undefined,
    PROVIDER_GOOGLE: 'google',
    __camera: camera,
  };
});

// Native screen containers: plain views that pass on `aria-hidden`, so a
// screen under another one is hidden from queries as it is on a phone.
jest.mock('react-native-screens', () => {
  const { createElement } = require('react');
  const { Text, View } = require('react-native');
  const container = name => {
    const Component = ({ children, style, 'aria-hidden': hidden }) =>
      createElement(View, { style, 'aria-hidden': hidden }, children);
    Component.displayName = name;
    return Component;
  };
  const ScreenStackItem = ({ children, headerConfig, ...props }) =>
    createElement(
      View,
      { 'aria-hidden': props['aria-hidden'] },
      headerConfig && !headerConfig.hidden
        ? createElement(Text, null, headerConfig.title)
        : null,
      children,
    );
  return {
    __esModule: true,
    enableScreens: jest.fn(),
    screensEnabled: () => true,
    compatibilityFlags: {},
    isSearchBarAvailableForCurrentPlatform: false,
    Screen: container('Screen'),
    ScreenContainer: container('ScreenContainer'),
    ScreenStack: container('ScreenStack'),
    ScreenStackItem,
    ScreenFooter: container('ScreenFooter'),
    ScreenStackHeaderBackButtonImage: container('HeaderBackButtonImage'),
    ScreenStackHeaderCenterView: container('HeaderCenterView'),
    ScreenStackHeaderLeftView: container('HeaderLeftView'),
    ScreenStackHeaderRightView: container('HeaderRightView'),
    ScreenStackHeaderSearchBarView: container('HeaderSearchBarView'),
    SearchBar: container('SearchBar'),
  };
});

// WebSockets are always injected (`LiveSocketClient`'s `createSocket`) in
// tests; a test that forgets to fails loudly instead of touching the network.
globalThis.WebSocket = jest.fn(() => {
  throw new Error('Tests must inject a fake WebSocket (createSocket)');
});

// TanStack Query delivers cache changes to components from a `setTimeout`
// batch, outside any `act()`: when a reply lands after a test's last await,
// React warns that the update was not wrapped in act. Deliver them inside a
// synchronous `act` (React 19) whenever the act environment is on, so they
// commit immediately like any other test-driven update. (While RNTL's
// `waitFor` polls, the environment is off and no warning applies.)
{
  const { act } = require('react');
  const { notifyManager } = require('@tanstack/react-query');
  notifyManager.setNotifyFunction(notify => {
    if (globalThis.IS_REACT_ACT_ENVIRONMENT) {
      act(notify);
    } else {
      notify();
    }
  });
}
