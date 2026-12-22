/** Render one stack screen on top of a stub "Main", as the app pushes it. */

import React from 'react';
import { Alert, Text, type AlertButton } from 'react-native';
import { NavigationContainer } from '@react-navigation/native';
import {
  createNativeStackNavigator,
  type NativeStackScreenProps,
} from '@react-navigation/native-stack';

import type { RootStackParamList } from '../src/navigation/types';
import type { AppServices } from '../src/services';
import { renderWithServices } from './render';

const Stack = createNativeStackNavigator<RootStackParamList>();
const MainStub = () => <Text>Main screen</Text>;

export function renderStackScreen<
  Name extends Exclude<keyof RootStackParamList, 'Main'>,
>(
  name: Name,
  component: React.ComponentType<
    NativeStackScreenProps<RootStackParamList, Name>
  >,
  params: RootStackParamList[Name],
  services: AppServices,
) {
  return renderWithServices(
    <NavigationContainer
      initialState={{ routes: [{ name: 'Main' }, { name, params }] }}
    >
      <Stack.Navigator>
        <Stack.Screen name="Main" component={MainStub} />
        <Stack.Screen
          name={name}
          component={component as React.ComponentType<object>}
        />
      </Stack.Navigator>
    </NavigationContainer>,
    services,
  );
}

/** Replaces the native alert; `button` finds one of the last alert's buttons. */
export function spyOnAlert() {
  const alert = jest.spyOn(Alert, 'alert').mockImplementation(() => {});
  return {
    alert,
    button(text: string): AlertButton {
      const buttons = alert.mock.lastCall?.[2] ?? [];
      const found = buttons.find(button => button.text === text);
      if (found === undefined) {
        throw new Error(`The last alert has no "${text}" button`);
      }
      return found;
    },
  };
}
