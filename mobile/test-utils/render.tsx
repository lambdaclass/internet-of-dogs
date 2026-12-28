/** Render a screen inside the app's providers, with test services. */

import React, { type ReactElement } from 'react';
import { act, render, screen } from '@testing-library/react-native';
import { QueryClientProvider } from '@tanstack/react-query';
import { SafeAreaProvider } from 'react-native-safe-area-context';

import { ServicesProvider, type AppServices } from '../src/services';

export function renderWithServices(ui: ReactElement, services: AppServices) {
  return render(
    <SafeAreaProvider>
      <ServicesProvider services={services}>
        <QueryClientProvider client={services.queryClient}>
          {ui}
        </QueryClientProvider>
      </ServicesProvider>
    </SafeAreaProvider>,
  );
}

/**
 * Wait until the app has started (the saved pets, then the session) and its
 * tabs have settled: React Navigation ends their first render and every switch
 * from a timer (a frame and 32 ms later), which is outside of `act` when a
 * test is over sooner.
 */
export function settleTabs() {
  return act(async () => {
    await new Promise<void>(resolve => {
      setTimeout(resolve, 100);
    });
  });
}

/** The Alerts tab, once it counts alerts that are not acknowledged. */
export function findAlertsBadge() {
  return screen.findByRole('button', {
    name: /^Alerts, tab, \d+ not acknowledged$/,
  });
}

/**
 * Run `change` and wait until the components show it: TanStack Query tells
 * them about cache changes from a `setTimeout` batch.
 */
export function applyToCache(change: () => void) {
  return act(async () => {
    change();
    await new Promise<void>(resolve => {
      setTimeout(resolve, 0);
    });
  });
}
