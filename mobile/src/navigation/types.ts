/** The signed-in screens and their parameters (`./RootNavigator.tsx`). */

import type { NavigatorScreenParams } from '@react-navigation/native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';

import type { MapRegion } from '../domain/geo';
import type { Uuid } from '../domain/types';

export type MainTabParamList = {
  Pets: undefined;
  Map: undefined;
  Alerts: undefined;
  Community: undefined;
  Settings: undefined;
};

export type RootStackParamList = {
  Main: NavigatorScreenParams<MainTabParamList> | undefined;
  DeviceDetail: { deviceId: Uuid };
  AddDevice: undefined;
  /** `region`: what the community map showed; its center is the first guess. */
  ReportDog: { region: MapRegion | null };
};

/** For `useNavigation` in any signed-in screen: the tabs are inside the stack. */
export type RootNavigation = NativeStackNavigationProp<RootStackParamList>;
