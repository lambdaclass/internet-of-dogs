/**
 * The signed-in app: the Map and Settings tabs, and the collar screens
 * stacked over them. Signing out unmounts it, so the next session starts on
 * the map again.
 */

import React, { useMemo } from 'react';
import { useColorScheme } from 'react-native';
import { createBottomTabNavigator } from '@react-navigation/bottom-tabs';
import {
  DarkTheme,
  DefaultTheme,
  NavigationContainer,
  type Theme,
} from '@react-navigation/native';
import { createNativeStackNavigator } from '@react-navigation/native-stack';

import { AddDeviceScreen } from '../screens/device/AddDeviceScreen';
import { DeviceDetailScreen } from '../screens/device/DeviceDetailScreen';
import { LiveMapScreen } from '../screens/map/LiveMapScreen';
import { SettingsScreen } from '../screens/settings/SettingsScreen';
import { usePalette } from '../ui/theme';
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
    <NavigationContainer theme={theme}>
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
  );
}

function MainTabs() {
  return (
    <Tabs.Navigator screenOptions={TAB_OPTIONS}>
      <Tabs.Screen name="Map" component={LiveMapScreen} />
      <Tabs.Screen name="Settings" component={SettingsScreen} />
    </Tabs.Navigator>
  );
}

/** Text tabs: the app has no icon set yet, and the default icon is a placeholder. */
const TAB_OPTIONS = {
  headerShown: false,
  tabBarIconStyle: { display: 'none' },
  tabBarLabelPosition: 'beside-icon',
  tabBarLabelStyle: { fontSize: 15, fontWeight: '600' },
} as const;
