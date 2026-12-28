/**
 * The signed-in app: the Pets, Map, Alerts, Community and Settings tabs, and
 * the collar and report screens stacked over them, below a banner while offline. Signing
 * out unmounts it, so the next session starts on the pets again.
 */

import React, { useMemo, useState } from 'react';
import { useColorScheme, View } from 'react-native';
import {
  createBottomTabNavigator,
  type BottomTabNavigationOptions,
} from '@react-navigation/bottom-tabs';
import {
  DarkTheme,
  DefaultTheme,
  getFocusedRouteNameFromRoute,
  NavigationContainer,
  type Theme,
} from '@react-navigation/native';
import { createNativeStackNavigator } from '@react-navigation/native-stack';
import { SafeAreaProvider } from 'react-native-safe-area-context';

import { OfflineBanner } from '../components/common/OfflineBanner';
import { useAlerts } from '../hooks/useAlerts';
import { AlertsScreen } from '../screens/alerts/AlertsScreen';
import { CommunityMapScreen } from '../screens/community/CommunityMapScreen';
import { ReportDogScreen } from '../screens/community/ReportDogScreen';
import { AddDeviceScreen } from '../screens/device/AddDeviceScreen';
import { DeviceDetailScreen } from '../screens/device/DeviceDetailScreen';
import { LiveMapScreen } from '../screens/map/LiveMapScreen';
import { PetsScreen } from '../screens/pets/PetsScreen';
import { SettingsScreen } from '../screens/settings/SettingsScreen';
import { useServices } from '../services';
import { TabIcon } from '../ui/TabIcon';
import { shared, usePalette } from '../ui/theme';
import { navigationRef } from './navigationRef';
import type { MainTabParamList, RootStackParamList } from './types';

const Stack = createNativeStackNavigator<RootStackParamList>();
const Tabs = createBottomTabNavigator<MainTabParamList>();

export function RootNavigator() {
  const colors = usePalette();
  const dark = useColorScheme() === 'dark';
  const theme = useMemo<Theme>(() => {
    const base = dark ? DarkTheme : DefaultTheme;
    return {
      ...base,
      colors: {
        ...base.colors,
        primary: colors.accent,
        background: colors.background,
        card: colors.card,
        text: colors.text,
        border: colors.border,
        notification: colors.error,
      },
    };
  }, [dark, colors]);

  return (
    <View style={[shared.screen, { backgroundColor: colors.background }]}>
      <OfflineBanner />
      {/* Its own insets: under the banner there is no status bar to avoid. */}
      <SafeAreaProvider>
        <NavigationContainer ref={navigationRef} theme={theme}>
          <Stack.Navigator>
            <Stack.Screen
              name="Main"
              component={MainTabs}
              options={({ route }) => ({
                headerShown: false,
                // The back button of the screens over it says where it goes.
                title: getFocusedRouteNameFromRoute(route) ?? 'Pets',
              })}
            />
            <Stack.Screen
              name="DeviceDetail"
              component={DeviceDetailScreen}
              options={{ title: 'Collar' }}
            />
            <Stack.Screen
              name="AddDevice"
              component={AddDeviceScreen}
              options={{ title: 'Add a collar' }}
            />
            <Stack.Screen
              name="ReportDog"
              component={ReportDogScreen}
              options={({ route }) => ({
                title:
                  route.params.report === undefined
                    ? 'Report a dog'
                    : 'Edit your report',
              })}
            />
          </Stack.Navigator>
        </NavigationContainer>
      </SafeAreaProvider>
    </View>
  );
}

function MainTabs() {
  const { mapStore } = useServices();
  const { unacknowledged } = useAlerts();
  // A pet is selected before there are screens only when the notification
  // that launched the app was about it (`showPetOnMap`).
  const [initialTab] = useState<keyof MainTabParamList>(() =>
    mapStore.getState().selectedDeviceId === null ? 'Pets' : 'Map',
  );
  return (
    <Tabs.Navigator initialRouteName={initialTab} screenOptions={tabOptions}>
      <Tabs.Screen
        name="Pets"
        component={PetsScreen}
        options={{ tabBarButtonTestID: 'tab-pets' }}
      />
      <Tabs.Screen
        name="Map"
        component={LiveMapScreen}
        options={{ tabBarButtonTestID: 'tab-map' }}
      />
      <Tabs.Screen
        name="Alerts"
        component={AlertsScreen}
        options={{
          tabBarButtonTestID: 'tab-alerts',
          ...(unacknowledged === 0 ? null : alertsTab(unacknowledged)),
        }}
      />
      <Tabs.Screen
        name="Community"
        component={CommunityMapScreen}
        options={{ tabBarButtonTestID: 'tab-community' }}
      />
      <Tabs.Screen
        name="Settings"
        component={SettingsScreen}
        options={{ tabBarButtonTestID: 'tab-settings' }}
      />
    </Tabs.Navigator>
  );
}

/**
 * Icons over labels (beside them on a wide screen), in React Navigation's own
 * sizes: five tabs fit the width of a small phone.
 */
const tabOptions = ({
  route,
}: {
  route: { name: keyof MainTabParamList };
}): BottomTabNavigationOptions => ({
  headerShown: false,
  tabBarIcon: ({ color, size }) => (
    <TabIcon name={route.name} color={color} size={size} />
  ),
});

const alertsTab = (unacknowledged: number): BottomTabNavigationOptions => ({
  tabBarAccessibilityLabel: `Alerts, tab, ${unacknowledged} not acknowledged`,
  tabBarBadge: unacknowledged > 99 ? '99+' : unacknowledged,
});
