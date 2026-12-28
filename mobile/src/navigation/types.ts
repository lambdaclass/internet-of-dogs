/** The signed-in screens and their parameters (`./RootNavigator.tsx`). */

import type { NavigatorScreenParams } from '@react-navigation/native';
import type { NativeStackNavigationProp } from '@react-navigation/native-stack';

import type { MapRegion } from '../domain/geo';
import type { CommunityReportDetail, Uuid } from '../domain/types';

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
  /**
   * `region`: what the community map showed; its center is the first guess.
   * `report`: one's own, to edit it instead of posting a new one.
   */
  ReportDog: { region: MapRegion | null; report?: CommunityReportDetail };
};

/** For `useNavigation` in any signed-in screen: the tabs are inside the stack. */
export type RootNavigation = NativeStackNavigationProp<RootStackParamList>;
