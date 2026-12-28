/**
 * Internet of Dogs mobile app (docs/mobile-app-plan.md): restores the last
 * known pets and the stored session, shows the sign-in screen or the
 * signed-in app (`RootNavigator`: map, alerts, community, collars, settings),
 * and keeps the live-updates WebSocket connected while signed in, applying
 * its events to the TanStack Query cache, this install registered for push
 * notifications, and requests paused while the server cannot be reached.
 *
 * @format
 */

import React, { useEffect, useState } from 'react';
import {
  ActivityIndicator,
  StatusBar,
  StyleSheet,
  Text,
  useColorScheme,
  View,
} from 'react-native';
import { SafeAreaProvider } from 'react-native-safe-area-context';
import { focusManager, useIsRestoring } from '@tanstack/react-query';
import { PersistQueryClientProvider } from '@tanstack/react-query-persist-client';
import { useStore } from 'zustand';

import { syncQueryCache } from './src/api/wsCacheSync';
import { queryKeys } from './src/api/queryKeys';
import { useConnectivity } from './src/hooks/useConnectivity';
import { usePushNotifications } from './src/hooks/usePushNotifications';
import { RootNavigator } from './src/navigation/RootNavigator';
import { SignInScreen } from './src/screens/auth/SignInScreen';
import {
  getAppServices,
  ServicesProvider,
  useServices,
  type AppServices,
} from './src/services';
import { persistOptions } from './src/state/queryPersister';
import { shared, usePalette } from './src/ui/theme';

export interface AppProps {
  /** Injected in tests; the app uses the shared services. */
  services?: AppServices;
}

function App({ services }: AppProps) {
  const [resolved] = useState(() => services ?? getAppServices());
  const isDarkMode = useColorScheme() === 'dark';

  return (
    <SafeAreaProvider>
      <ServicesProvider services={resolved}>
        <PersistQueryClientProvider
          client={resolved.queryClient}
          persistOptions={persistOptions(resolved.queryPersister)}
        >
          <StatusBar barStyle={isDarkMode ? 'light-content' : 'dark-content'} />
          <SessionGate />
        </PersistQueryClientProvider>
      </ServicesProvider>
    </SafeAreaProvider>
  );
}

function SessionGate() {
  const { authStore, mapStore, liveSocket, queryClient, appState } =
    useServices();
  const status = useStore(authStore, state => state.status);
  const token = useStore(authStore, state => state.token);

  // The session after the saved pets: if it is gone, so must they be, and
  // they cannot arrive once they were removed.
  const isRestoring = useIsRestoring();
  useEffect(() => {
    if (!isRestoring) {
      authStore.getState().bootstrap();
    }
  }, [authStore, isRestoring]);

  // React Native has no window focus: refetch stale queries when the app
  // comes back to the foreground instead.
  useEffect(() => {
    const subscription = appState.addEventListener('change', state =>
      focusManager.setFocused(state === 'active'),
    );
    return () => subscription.remove();
  }, [appState]);

  useEffect(
    () => syncQueryCache(liveSocket, queryClient),
    [liveSocket, queryClient],
  );

  // A refused handshake: check the session (a 401 there signs out).
  useEffect(
    () =>
      liveSocket.onUnauthorized(() => {
        authStore.getState().verifySession();
      }),
    [liveSocket, authStore],
  );

  useEffect(() => {
    if (status === 'authenticated' && token !== null) {
      liveSocket.connect(token);
    } else {
      liveSocket.disconnect();
    }
  }, [status, token, liveSocket]);

  // Never show one account's data to the next. (What is saved on the phone is
  // removed by the store.)
  useEffect(() => {
    if (status === 'unauthenticated') {
      queryClient.removeQueries({ queryKey: queryKeys.devices });
      queryClient.removeQueries({ queryKey: queryKeys.community });
      mapStore.getState().reset();
    }
  }, [status, queryClient, mapStore]);

  useEffect(() => () => liveSocket.disconnect(), [liveSocket]);

  useConnectivity();
  usePushNotifications();

  switch (status) {
    case 'loading':
      return <Splash />;
    case 'unauthenticated':
      return <SignInScreen />;
    case 'authenticated':
      return <RootNavigator />;
  }
}

function Splash() {
  const colors = usePalette();
  return (
    <View
      style={[
        shared.screen,
        styles.splash,
        { backgroundColor: colors.background },
      ]}
      testID="session-loading"
    >
      <ActivityIndicator />
      <Text style={{ color: colors.muted }}>Restoring your session…</Text>
    </View>
  );
}

const styles = StyleSheet.create({
  splash: {
    alignItems: 'center',
    justifyContent: 'center',
    gap: 12,
  },
});

export default App;
