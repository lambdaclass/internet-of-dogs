/**
 * The signed-in app: the Map, Alerts, Community and Settings tabs, and the
 * collar screens stacked over them, below a banner while offline. Signing out
 * unmounts it, so the next session starts on the map again.
 */

import React, { useMemo } from 'react';
import {
  StyleSheet,
  Text,
  useColorScheme,
  View,
  type ColorValue,
} from 'react-native';
import { createBottomTabNavigator } from '@react-navigation/bottom-tabs';
import {
  DarkTheme,
  DefaultTheme,
  NavigationContainer,
  type Theme,
} from '@react-navigation/native';
import { createNativeStackNavigator } from '@react-navigation/native-stack';
import { SafeAreaProvider } from 'react-native-safe-area-context';

import { OfflineBanner } from '../components/common/OfflineBanner';
import { useAlerts } from '../hooks/useAlerts';
import { AlertsScreen } from '../screens/alerts/AlertsScreen';
import { CommunityMapScreen } from '../screens/community/CommunityMapScreen';
import { AddDeviceScreen } from '../screens/device/AddDeviceScreen';
import { DeviceDetailScreen } from '../screens/device/DeviceDetailScreen';
import { LiveMapScreen } from '../screens/map/LiveMapScreen';
import { SettingsScreen } from '../screens/settings/SettingsScreen';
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
              options={{ headerShown: false, title: 'Map' }}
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
          </Stack.Navigator>
        </NavigationContainer>
      </SafeAreaProvider>
    </View>
  );
}

function MainTabs() {
  const { unacknowledged } = useAlerts();
  return (
    <Tabs.Navigator screenOptions={TAB_OPTIONS}>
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

const styles = StyleSheet.create({
  tabLabel: {
    fontSize: 13,
    fontWeight: '600',
  },
  badgedLabel: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 4,
  },
  badge: {
    minWidth: 18,
    borderRadius: 9,
    paddingHorizontal: 5,
    fontSize: 11,
    lineHeight: 18,
    fontWeight: '700',
    textAlign: 'center',
    overflow: 'hidden',
  },
});

/** Text tabs: the app has no icon set yet, and the default icon is a placeholder. */
const TAB_OPTIONS = {
  headerShown: false,
  tabBarIconStyle: { display: 'none' },
  tabBarLabelPosition: 'beside-icon',
  tabBarLabelStyle: styles.tabLabel,
} as const;

/** React Navigation's own `tabBarBadge` is part of the icon, which is hidden. */
const alertsTab = (unacknowledged: number) => ({
  tabBarAccessibilityLabel: `Alerts, tab, ${unacknowledged} not acknowledged`,
  tabBarLabel: ({ color }: { color: ColorValue }) => (
    <BadgedLabel text="Alerts" color={color} count={unacknowledged} />
  ),
});

function BadgedLabel({
  text,
  color,
  count,
}: {
  text: string;
  color: ColorValue;
  count: number;
}) {
  const colors = usePalette();
  return (
    <View style={styles.badgedLabel}>
      <Text style={[styles.tabLabel, { color }]}>{text}</Text>
      <Text
        style={[
          styles.badge,
          { color: colors.card, backgroundColor: colors.error },
        ]}
        testID="alerts-badge"
      >
        {count > 99 ? '99+' : count}
      </Text>
    </View>
  );
}
